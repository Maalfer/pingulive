use anyhow::{anyhow, Context, Result};
use ashpd::desktop::screencast::{
    CursorMode, Screencast, SelectSourcesOptions, SourceType,
};
use ashpd::desktop::PersistMode;
use pipewire as pw;
use pw::{properties::properties, spa};
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Once};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct RawVideoFrame {
    pub width: u32,
    pub height: u32,
    pub data: Arc<Vec<u8>>, // RGBA8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalCaptureKind {
    Window,
    Monitor,
}

pub type FrameCallback = Arc<dyn Fn(RawVideoFrame) + Send + Sync>;
pub type EndedCallback = Box<dyn FnOnce() + Send>;

pub struct CaptureHandle {
    session: ashpd::desktop::Session<Screencast>,
    cancelled: Arc<AtomicBool>,
    pub restore_token: Option<String>,
    _worker: JoinHandle<()>,
}

impl CaptureHandle {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub async fn close(&self) -> Result<()> {
        self.session
            .close()
            .await
            .context("No se pudo cerrar la sesión de captura del portal")
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub async fn start_portal_capture(
    kind: PortalCaptureKind,
    restore_token: Option<String>,
    fps_limit: Arc<AtomicU32>,
    on_frame: FrameCallback,
    on_ended: EndedCallback,
) -> Result<CaptureHandle> {
    let portal = Screencast::new()
        .await
        .context("El portal ScreenCast de COSMIC/Wayland no está disponible")?;
    let source_types = portal
        .available_source_types()
        .await
        .context("No se pudieron consultar los tipos de captura disponibles")?;

    let (required_type, label) = match kind {
        PortalCaptureKind::Window => (SourceType::WINDOW, "ventanas"),
        PortalCaptureKind::Monitor => (SourceType::MONITOR, "monitores"),
    };
    if !source_types.contains(required_type) {
        return Err(anyhow!(
            "El portal ScreenCast no permite capturar {label} en esta sesión"
        ));
    }

    let session = portal
        .create_session(Default::default())
        .await
        .context("No se pudo crear una sesión de captura en el portal")?;

    let mut select_opts = SelectSourcesOptions::default()
        .set_sources(required_type)
        .set_multiple(false)
        .set_cursor_mode(CursorMode::EMBEDDED)
        .set_persist_mode(PersistMode::ExplicitlyRevoked);
    if let Some(ref token) = restore_token {
        if !token.trim().is_empty() {
            select_opts = select_opts.set_restore_token(Some(token.as_str()));
        }
    }

    portal
        .select_sources(&session, select_opts)
        .await
        .context("No se pudo abrir el selector del portal")?
        .response()
        .context("Se canceló la selección de captura")?;

    let streams = portal
        .start(&session, None, Default::default())
        .await
        .context("No se pudo iniciar la captura")?
        .response()
        .context("Se canceló el inicio de captura")?;

    let new_token = streams.restore_token().map(|s| s.to_string());
    let stream = streams
        .streams()
        .first()
        .ok_or_else(|| anyhow!("El portal no devolvió ningún flujo de vídeo"))?;
    let remote_fd = portal
        .open_pipe_wire_remote(&session, Default::default())
        .await
        .context("No se pudo conectar al flujo PipeWire del portal")?;

    let node_id = stream.pipe_wire_node_id();
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let worker = std::thread::Builder::new()
        .name("pingulive-pw-capture".to_string())
        .spawn(move || {
            if let Err(error) = run_pipewire_capture(
                remote_fd,
                node_id,
                fps_limit,
                on_frame,
                on_ended,
                worker_cancelled,
                ready_tx.clone(),
            ) {
                let _ = ready_tx.send(Err(error.to_string()));
                tracing::warn!("Captura PipeWire terminó: {error:#}");
            }
        })
        .context("No se pudo iniciar el lector de vídeo PipeWire")?;

    let readiness =
        tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(8)))
            .await
            .context("Falló la espera del lector PipeWire")?;
    match readiness {
        Ok(Ok(())) => Ok(CaptureHandle {
            session,
            cancelled,
            restore_token: new_token,
            _worker: worker,
        }),
        Ok(Err(error)) => {
            cancelled.store(true, Ordering::Release);
            let _ = session.close().await;
            Err(anyhow!("No se pudo recibir vídeo PipeWire: {error}"))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            cancelled.store(true, Ordering::Release);
            let _ = session.close().await;
            Err(anyhow!(
                "El lector PipeWire terminó antes de entregar vídeo"
            ))
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            cancelled.store(true, Ordering::Release);
            let _ = session.close().await;
            Err(anyhow!(
                "No se recibió ningún fotograma PipeWire en 8 segundos"
            ))
        }
    }
}

struct CaptureData {
    fps_limit: Arc<AtomicU32>,
    on_frame: FrameCallback,
    on_ended: Option<EndedCallback>,
    format: Option<spa::param::video::VideoInfoRaw>,
    cancelled: Arc<AtomicBool>,
    ready: Option<mpsc::SyncSender<Result<(), String>>>,
    last_frame: Instant,
    last_warning: Instant,
}

fn run_pipewire_capture(
    remote_fd: OwnedFd,
    node_id: u32,
    fps_limit: Arc<AtomicU32>,
    on_frame: FrameCallback,
    on_ended: EndedCallback,
    cancelled: Arc<AtomicBool>,
    ready: mpsc::SyncSender<Result<(), String>>,
) -> Result<()> {
    static PIPEWIRE_INIT: Once = Once::new();
    PIPEWIRE_INIT.call_once(pw::init);

    let mainloop = pw::main_loop::MainLoop::new(None)
        .context("No se pudo crear el bucle principal PipeWire")?;
    let context = pw::context::Context::new(&mainloop)
        .context("No se pudo crear el contexto PipeWire")?;
    let core = context
        .connect_fd(remote_fd, None)
        .context("No se pudo conectar al PipeWire del portal")?;
    let stream = pw::stream::Stream::new(
        &core,
        "Pingulive PipeWire Capture",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .context("No se pudo crear el flujo PipeWire")?;

    let loop_handle = mainloop.clone();
    let param_loop = mainloop.clone();
    let process_loop = mainloop.clone();
    let listener = stream
        .add_local_listener_with_user_data(CaptureData {
            fps_limit,
            on_frame,
            on_ended: Some(on_ended),
            format: None,
            cancelled: Arc::clone(&cancelled),
            ready: Some(ready),
            last_frame: Instant::now() - Duration::from_secs(1),
            last_warning: Instant::now() - Duration::from_secs(5),
        })
        .state_changed(move |_, data, _, new| {
            if matches!(new, pw::stream::StreamState::Error(_)) {
                if let Some(ready) = data.ready.take() {
                    let _ = ready.send(Err("el flujo PipeWire entró en estado de error".into()));
                }
                if !data.cancelled.load(Ordering::Acquire) {
                    if let Some(cb) = data.on_ended.take() {
                        cb();
                    }
                }
                loop_handle.quit();
            } else if new == pw::stream::StreamState::Unconnected && data.ready.is_none() {
                if !data.cancelled.load(Ordering::Acquire) {
                    if let Some(cb) = data.on_ended.take() {
                        cb();
                    }
                }
                loop_handle.quit();
            }
        })
        .param_changed(move |_, data, id, param| {
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            let Some(param) = param else {
                return;
            };
            let mut format = spa::param::video::VideoInfoRaw::new();
            if let Err(error) = format.parse(param) {
                if let Some(ready) = data.ready.take() {
                    let _ = ready.send(Err(format!("formato de vídeo inválido: {error}")));
                }
                param_loop.quit();
                return;
            }
            let raw_fmt = format.format().as_raw();
            if raw_fmt != spa::param::video::VideoFormat::BGRx.as_raw()
                && raw_fmt != spa::param::video::VideoFormat::BGRA.as_raw()
                && raw_fmt != spa::param::video::VideoFormat::RGBx.as_raw()
                && raw_fmt != spa::param::video::VideoFormat::RGBA.as_raw()
            {
                if let Some(ready) = data.ready.take() {
                    let _ = ready.send(Err(format!(
                        "formato PipeWire no compatible: {:?}",
                        format.format()
                    )));
                }
                param_loop.quit();
                return;
            }
            data.format = Some(format);
        })
        .process(move |stream, data| {
            if data.cancelled.load(Ordering::Acquire) {
                process_loop.quit();
                return;
            }

            let fps = data.fps_limit.load(Ordering::Relaxed).clamp(1, 60);
            if data.last_frame.elapsed() < Duration::from_secs_f64(1.0 / fps as f64) {
                // Still dequeue to avoid stalling PipeWire buffer queue.
                let _ = stream.dequeue_buffer();
                return;
            }

            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let Some(frame_data) = buffer.datas_mut().first_mut() else {
                return;
            };
            let (offset, chunk_size, stride) = {
                let chunk = frame_data.chunk();
                (chunk.offset() as usize, chunk.size() as usize, chunk.stride())
            };
            let Some(bytes) = frame_data.data() else {
                return;
            };
            let Some(format) = data.format.as_ref() else {
                return;
            };
            match frame_to_rgba(bytes, offset, chunk_size, stride, format) {
                Ok(frame) => {
                    (data.on_frame)(frame);
                    data.last_frame = Instant::now();
                    if let Some(ready) = data.ready.take() {
                        let _ = ready.send(Ok(()));
                    }
                }
                Err(error) if data.last_warning.elapsed() >= Duration::from_secs(5) => {
                    tracing::warn!("No se pudo convertir fotograma PipeWire: {error}");
                    data.last_warning = Instant::now();
                }
                Err(_) => {}
            }
        })
        .register()
        .context("No se pudieron registrar los callbacks de PipeWire")?;

    let format = video_format_pod()?;
    let mut params = [spa::pod::Pod::from_bytes(&format)
        .context("No se pudo construir el formato de vídeo PipeWire")?];
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(node_id),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .context("No se pudo conectar al flujo PipeWire seleccionado")?;
    mainloop.run();
    drop(listener);
    Ok(())
}

fn video_format_pod() -> Result<Vec<u8>> {
    let object = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(
            spa::param::format::FormatProperties::MediaType,
            Id,
            spa::param::format::MediaType::Video
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::MediaSubtype,
            Id,
            spa::param::format::MediaSubtype::Raw
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            spa::param::video::VideoFormat::BGRx,
            spa::param::video::VideoFormat::BGRx,
            spa::param::video::VideoFormat::BGRA,
            spa::param::video::VideoFormat::RGBx,
            spa::param::video::VideoFormat::RGBA,
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            spa::utils::Rectangle {
                width: 1280,
                height: 720
            },
            spa::utils::Rectangle {
                width: 1,
                height: 1
            },
            spa::utils::Rectangle {
                width: 8192,
                height: 8192
            }
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction { num: 30, denom: 1 },
            spa::utils::Fraction { num: 1, denom: 1 },
            spa::utils::Fraction { num: 60, denom: 1 }
        ),
    );
    let serialized = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(object),
    )
    .map_err(|error| anyhow!("No se pudo serializar el formato de vídeo: {error}"))?;
    Ok(serialized.0.into_inner())
}

fn frame_to_rgba(
    data: &[u8],
    offset: usize,
    chunk_size: usize,
    stride: i32,
    format: &spa::param::video::VideoInfoRaw,
) -> Result<RawVideoFrame> {
    let size = format.size();
    let (width, height) = (size.width as usize, size.height as usize);
    if width == 0 || height == 0 || width > 8192 || height > 8192 {
        return Err(anyhow!("dimensiones de fotograma inválidas: {width}x{height}"));
    }
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| anyhow!("desbordamiento al calcular el ancho del fotograma"))?;
    let stride_bytes = stride.unsigned_abs() as usize;
    if stride_bytes < row_bytes {
        return Err(anyhow!("stride PipeWire menor que el ancho del fotograma"));
    }
    let required = stride_bytes
        .checked_mul(height - 1)
        .and_then(|bytes| bytes.checked_add(row_bytes))
        .ok_or_else(|| anyhow!("desbordamiento al calcular el tamaño del fotograma"))?;
    let end = offset
        .checked_add(required)
        .ok_or_else(|| anyhow!("desbordamiento del buffer PipeWire"))?;
    if required > chunk_size || end > data.len() {
        return Err(anyhow!("buffer PipeWire incompleto"));
    }

    let raw_fmt = format.format().as_raw();
    let is_bgr = raw_fmt == spa::param::video::VideoFormat::BGRx.as_raw()
        || raw_fmt == spa::param::video::VideoFormat::BGRA.as_raw();
    let has_alpha = raw_fmt == spa::param::video::VideoFormat::BGRA.as_raw()
        || raw_fmt == spa::param::video::VideoFormat::RGBA.as_raw();

    // Downsample 2x on very large >2560px frames to keep 60fps real-time compositing smooth.
    let step = if width > 2560 || height > 1440 { 2 } else { 1 };
    let out_w = (width / step).max(1);
    let out_h = (height / step).max(1);
    let mut rgba = vec![0u8; out_w * out_h * 4];

    for dy in 0..out_h {
        let y = dy * step;
        let source_y = if stride < 0 { height - 1 - y } else { y };
        let src_row = &data[offset + source_y * stride_bytes..offset + source_y * stride_bytes + row_bytes];
        let dst_row = &mut rgba[dy * out_w * 4..(dy + 1) * out_w * 4];

        if step == 1 {
            if !is_bgr && has_alpha {
                dst_row.copy_from_slice(src_row);
            } else {
                for (src_px, dst_px) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                    if is_bgr {
                        dst_px[0] = src_px[2];
                        dst_px[1] = src_px[1];
                        dst_px[2] = src_px[0];
                    } else {
                        dst_px[0] = src_px[0];
                        dst_px[1] = src_px[1];
                        dst_px[2] = src_px[2];
                    }
                    dst_px[3] = if has_alpha { src_px[3] } else { 255 };
                }
            }
        } else {
            for (dx, dst_px) in dst_row.chunks_exact_mut(4).enumerate() {
                let sx = dx * step * 4;
                let src_px = &src_row[sx..sx + 4];
                if is_bgr {
                    dst_px[0] = src_px[2];
                    dst_px[1] = src_px[1];
                    dst_px[2] = src_px[0];
                } else {
                    dst_px[0] = src_px[0];
                    dst_px[1] = src_px[1];
                    dst_px[2] = src_px[2];
                }
                dst_px[3] = if has_alpha { src_px[3] } else { 255 };
            }
        }
    }

    Ok(RawVideoFrame {
        width: out_w as u32,
        height: out_h as u32,
        data: Arc::new(rgba),
    })
}
