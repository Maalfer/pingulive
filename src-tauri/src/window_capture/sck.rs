//! Captura de ventanas y pantallas en macOS mediante ScreenCaptureKit.

use super::ffmpeg::capped_even_dims;
use super::{EndedCallback, FrameCallback, RawVideoFrame};
use screencapturekit::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Ventana de macOS enumerada para el selector de fuentes.
pub struct MacosWindow {
    pub id: u32,
    pub title: String,
    pub owner: String,
}

pub struct MacosDisplay {
    pub id: u32,
    pub width: u32,
    pub height: u32,
}

pub fn list_displays() -> Vec<MacosDisplay> {
    init_cg();
    let Ok(content) = SCShareableContent::get() else {
        return Vec::new();
    };
    content
        .displays()
        .into_iter()
        .map(|display| MacosDisplay {
            id: display.display_id(),
            width: display.width(),
            height: display.height(),
        })
        .collect()
}

/// Ventanas capturables: visibles, con título y sin pertenecer a esta app
/// (la preview propia dentro del lienzo crearía un bucle de retroalimentación).
pub fn list_windows() -> Vec<MacosWindow> {
    let Ok(content) = SCShareableContent::create()
        .with_on_screen_windows_only(true)
        .with_exclude_desktop_windows(true)
        .get()
    else {
        return Vec::new();
    };
    let own_pid = std::process::id() as i32;
    let mut windows: Vec<MacosWindow> = content
        .windows()
        .into_iter()
        .filter(|w| w.is_on_screen())
        .filter(|w| w.title().is_some_and(|t| !t.trim().is_empty()))
        .filter(|w| {
            w.owning_application()
                .is_none_or(|app| app.process_id() != own_pid)
        })
        .map(|w| MacosWindow {
            id: w.window_id(),
            title: w.title().unwrap_or_default(),
            owner: w
                .owning_application()
                .map(|app| app.application_name())
                .unwrap_or_default(),
        })
        .collect();
    windows.sort_by(|a, b| a.owner.cmp(&b.owner).then_with(|| a.title.cmp(&b.title)));
    windows
}

/// Inicia la captura de una ventana. El hilo termina al activarse `cancelled`
/// o cuando la ventana deja de producir frames (cerrada).
pub fn start(
    window_id: u32,
    fps: u32,
    max_width: u32,
    max_height: u32,
    on_frame: FrameCallback,
    on_ended: EndedCallback,
    cancelled: Arc<AtomicBool>,
) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("pingulive-sck".into())
        .spawn(move || {
            run_capture(
                CaptureTarget::Window(window_id),
                fps,
                max_width,
                max_height,
                on_frame,
                on_ended,
                cancelled,
            )
        })
        .expect("no se pudo crear el hilo de ScreenCaptureKit")
}

pub fn start_display(
    display_id: u32,
    fps: u32,
    max_width: u32,
    max_height: u32,
    on_frame: FrameCallback,
    on_ended: EndedCallback,
    cancelled: Arc<AtomicBool>,
) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("pingulive-sck-display".into())
        .spawn(move || {
            run_capture(
                CaptureTarget::Display(display_id),
                fps,
                max_width,
                max_height,
                on_frame,
                on_ended,
                cancelled,
            )
        })
        .expect("no se pudo crear el hilo de ScreenCaptureKit")
}

enum CaptureTarget {
    Window(u32),
    Display(u32),
}

fn init_cg() {
    extern "C" {
        // Símbolo del bridge Swift del crate: inicializa CoreGraphics para
        // evitar crashes CGS_REQUIRE_INIT en llamadas a ScreenCaptureKit.
        fn sc_initialize_core_graphics();
    }
    unsafe { sc_initialize_core_graphics() }
}

fn run_capture(
    target: CaptureTarget,
    fps: u32,
    max_width: u32,
    max_height: u32,
    on_frame: FrameCallback,
    on_ended: EndedCallback,
    cancelled: Arc<AtomicBool>,
) {
    let mut on_ended = Some(on_ended);
    let end_capture = |on_ended: &mut Option<EndedCallback>| {
        if let Some(cb) = on_ended.take() {
            cb();
        }
    };

    init_cg();

    let content = match SCShareableContent::get() {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("ScreenCaptureKit: no se pudo obtener el contenido capturable: {e}");
            end_capture(&mut on_ended);
            return;
        }
    };

    let (filter, width, height, target_name) = match target {
        CaptureTarget::Window(window_id) => {
            let Some(window) = content
                .windows()
                .into_iter()
                .find(|w| w.window_id() == window_id)
            else {
                tracing::warn!("ScreenCaptureKit: la ventana {window_id} ya no existe");
                end_capture(&mut on_ended);
                return;
            };
            let size = window.frame().size;
            let (width, height) = capped_even_dims(
                (size.width * 2.0).round().max(2.0) as u32,
                (size.height * 2.0).round().max(2.0) as u32,
                max_width,
                max_height,
            );
            let filter = match SCContentFilter::create().with_window(&window).build() {
                Ok(filter) => filter,
                Err(error) => {
                    tracing::warn!(
                        "ScreenCaptureKit: no se pudo crear el filtro de ventana: {error}"
                    );
                    end_capture(&mut on_ended);
                    return;
                }
            };
            (filter, width, height, format!("ventana {window_id}"))
        }
        CaptureTarget::Display(display_id) => {
            let Some(display) = content
                .displays()
                .into_iter()
                .find(|display| display.display_id() == display_id)
            else {
                tracing::warn!("ScreenCaptureKit: la pantalla {display_id} ya no existe");
                end_capture(&mut on_ended);
                return;
            };
            let (width, height) =
                capped_even_dims(display.width(), display.height(), max_width, max_height);
            let filter = match SCContentFilter::create()
                .with_display(&display)
                .with_excluding_windows(&[])
                .build()
            {
                Ok(filter) => filter,
                Err(error) => {
                    tracing::warn!(
                        "ScreenCaptureKit: no se pudo crear el filtro de pantalla: {error}"
                    );
                    end_capture(&mut on_ended);
                    return;
                }
            };
            (filter, width, height, format!("pantalla {display_id}"))
        }
    };

    let config = SCStreamConfiguration::new()
        .with_width(width)
        .with_height(height)
        .with_pixel_format(PixelFormat::BGRA)
        .with_fps(fps.clamp(1, 60))
        .with_scales_to_fit(true)
        .with_shows_cursor(true)
        .with_queue_depth(2);

    let mut stream = match SCStream::new(&filter, &config) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("ScreenCaptureKit: no se pudo crear el stream: {e}");
            end_capture(&mut on_ended);
            return;
        }
    };

    let frame_count = Arc::new(AtomicU64::new(0));
    let handler_count = Arc::clone(&frame_count);
    let handler_cb = Arc::clone(&on_frame);
    let handler_result = stream.add_output_handler(
        move |sample: CMSampleBuffer, of_type: SCStreamOutputType| {
            if !matches!(of_type, SCStreamOutputType::Screen) {
                return;
            }
            let Some(pixel_buffer) = sample.pixel_buffer() else {
                return;
            };
            let Ok(guard) = pixel_buffer.lock_read_only() else {
                return;
            };
            let (w, h) = (guard.width(), guard.height());
            if w == 0 || h == 0 {
                return;
            }
            let stride = guard.bytes_per_row();
            let row_bytes = w * 4;
            // Solo aceptamos BGRA packed (0x42475241); otro formato se descarta.
            if guard.pixel_format() != 0x4247_5241 {
                return;
            }
            // SAFETY: el guard mantiene el CVPixelBuffer bloqueado mientras
            // la referencia existe; no se guarda ni se comparte.
            let Some(src) = (unsafe { guard.as_slice() }) else {
                return;
            };
            if src.len() < (h - 1) * stride + row_bytes {
                return;
            }
            let mut rgba = vec![0u8; w * h * 4];
            for y in 0..h {
                let src_row = &src[y * stride..y * stride + row_bytes];
                let dst_row = &mut rgba[y * row_bytes..(y + 1) * row_bytes];
                for (d, s) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                    // BGRA -> RGBA
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = s[3];
                }
            }
            handler_count.fetch_add(1, Ordering::Relaxed);
            handler_cb(RawVideoFrame {
                width: w as u32,
                height: h as u32,
                data: Arc::new(rgba),
            });
        },
        SCStreamOutputType::Screen,
    );
    if let Err(e) = handler_result {
        tracing::warn!("ScreenCaptureKit: no se pudo registrar el handler de frames: {e}");
        end_capture(&mut on_ended);
        return;
    }

    if let Err(e) = stream.start_capture() {
        tracing::warn!("ScreenCaptureKit: start_capture falló: {e}");
        end_capture(&mut on_ended);
        return;
    }

    // Vigilancia: cancelación externa + ventana cerrada (stream muda).
    let started = Instant::now();
    let mut last_frames = frame_count.load(Ordering::Relaxed);
    let mut last_change = Instant::now();
    while !cancelled.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
        let now = frame_count.load(Ordering::Relaxed);
        if now != last_frames {
            last_frames = now;
            last_change = Instant::now();
        } else if started.elapsed() > Duration::from_secs(4)
            && last_change.elapsed() > Duration::from_secs(4)
        {
            tracing::warn!("ScreenCaptureKit: {target_name} dejó de producir frames");
            end_capture(&mut on_ended);
            break;
        }
    }
    let _ = stream.stop_capture();
}
