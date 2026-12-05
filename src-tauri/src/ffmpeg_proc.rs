use crate::audio;
use crate::compositor::Compositor;
use crate::config::{AppConfig, RecordingEncoder};
use anyhow::{anyhow, Context, Result};
use serde::Serialize;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, Mutex};

#[derive(Debug, Clone)]
pub enum GpuEncoder {
    Nvenc,
    Vaapi(PathBuf),
    /// VideoToolbox de Apple: GPU de todos los Mac (Intel y Apple Silicon, M1→M5).
    VideoToolbox,
}

#[derive(Debug, Clone, Serialize)]
pub struct GpuCapability {
    pub available: bool,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelinePurpose {
    Stream,
    Recording,
}

static GPU_CACHE: tokio::sync::OnceCell<Mutex<Option<(String, Result<GpuEncoder, String>)>>> =
    tokio::sync::OnceCell::const_new();

async fn get_gpu_cache() -> &'static Mutex<Option<(String, Result<GpuEncoder, String>)>> {
    GPU_CACHE.get_or_init(|| async { Mutex::new(None) }).await
}

pub async fn detect_gpu_encoder_cached(ffmpeg_path: &str) -> Result<GpuEncoder> {
    let cache = get_gpu_cache().await;
    {
        let guard = cache.lock().await;
        if let Some((cached_path, res)) = guard.as_ref() {
            if cached_path == ffmpeg_path {
                return res.clone().map_err(|msg| anyhow!(msg));
            }
        }
    }

    let path_owned = ffmpeg_path.to_string();
    let probed = tokio::task::spawn_blocking(move || detect_gpu_encoder(&path_owned))
        .await
        .context("Error al consultar codificadores GPU")?
        .map_err(|e| e.to_string());

    let mut guard = cache.lock().await;
    *guard = Some((ffmpeg_path.to_string(), probed.clone()));
    probed.map_err(|msg| anyhow!(msg))
}

pub async fn gpu_capability(ffmpeg_path: &str) -> GpuCapability {
    match detect_gpu_encoder_cached(ffmpeg_path).await {
        Ok(GpuEncoder::Nvenc) => GpuCapability {
            available: true,
            label: "NVENC (NVIDIA)".to_string(),
        },
        Ok(GpuEncoder::Vaapi(dev)) => GpuCapability {
            available: true,
            label: format!("VAAPI ({})", dev.display()),
        },
        Ok(GpuEncoder::VideoToolbox) => GpuCapability {
            available: true,
            label: "VideoToolbox (Apple)".to_string(),
        },
        Err(err) => GpuCapability {
            available: false,
            label: format!("Solo CPU ({err})"),
        },
    }
}

pub fn detect_gpu_encoder(ffmpeg_path: &str) -> Result<GpuEncoder> {
    let output = std::process::Command::new(ffmpeg_path)
        .args(["-hide_banner", "-encoders"])
        .output()
        .with_context(|| format!("No se pudo consultar FFmpeg en {ffmpeg_path}"))?;
    if !output.status.success() {
        return Err(anyhow!(
            "FFmpeg no pudo enumerar los codificadores disponibles"
        ));
    }
    let encoders = String::from_utf8_lossy(&output.stdout);
    let mut failures = Vec::new();

    if encoders.contains("h264_vaapi") {
        let mut found_render_node = false;
        match std::fs::read_dir("/dev/dri") {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let device = entry.path();
                    if !device
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("renderD"))
                    {
                        continue;
                    }
                    found_render_node = true;
                    let result = std::process::Command::new(ffmpeg_path)
                        .args(["-hide_banner", "-loglevel", "error", "-vaapi_device"])
                        .arg(&device)
                        .args([
                            "-f",
                            "lavfi",
                            "-i",
                            "testsrc2=size=320x240:rate=1",
                            "-frames:v",
                            "1",
                            "-vf",
                            "format=nv12,hwupload",
                            "-c:v",
                            "h264_vaapi",
                            "-f",
                            "null",
                            "-",
                        ])
                        .output();
                    match result {
                        Ok(result) if result.status.success() => {
                            return Ok(GpuEncoder::Vaapi(device));
                        }
                        Ok(result) => failures.push(format!(
                            "VAAPI {}: {}",
                            device.display(),
                            String::from_utf8_lossy(&result.stderr).trim()
                        )),
                        Err(error) => failures.push(format!("VAAPI {}: {error}", device.display())),
                    }
                }
            }
            Err(error) => failures.push(format!("No se pudo enumerar /dev/dri: {error}")),
        }
        if !found_render_node {
            failures.push("VAAPI: no se encontraron nodos de renderizado en /dev/dri.".to_string());
        }
    }

    if encoders.contains("h264_nvenc") {
        let result = std::process::Command::new(ffmpeg_path)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=1",
                "-frames:v",
                "1",
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p4",
                "-tune",
                "ll",
                "-f",
                "null",
                "-",
            ])
            .output();
        match result {
            Ok(result) if result.status.success() => return Ok(GpuEncoder::Nvenc),
            Ok(result) => failures.push(format!(
                "NVENC: {}",
                String::from_utf8_lossy(&result.stderr).trim()
            )),
            Err(error) => failures.push(format!("NVENC: {error}")),
        }
    }

    if encoders.contains("h264_videotoolbox") {
        let result = std::process::Command::new(ffmpeg_path)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=1",
                "-frames:v",
                "1",
                "-c:v",
                "h264_videotoolbox",
                "-f",
                "null",
                "-",
            ])
            .output();
        match result {
            Ok(result) if result.status.success() => return Ok(GpuEncoder::VideoToolbox),
            Ok(result) => failures.push(format!(
                "VideoToolbox: {}",
                String::from_utf8_lossy(&result.stderr).trim()
            )),
            Err(error) => failures.push(format!("VideoToolbox: {error}")),
        }
    }

    let detail = if failures.is_empty() {
        "FFmpeg no anuncia codificadores H.264 VAAPI, NVENC ni VideoToolbox.".to_string()
    } else {
        failures.join(" | ")
    };
    Err(anyhow!(
        "No se pudo inicializar un codificador de GPU compatible: {detail}"
    ))
}

/// Configures video+audio inputs and encoding on `cmd` for either streaming or recording.
/// Returns `true` if `ffmpeg` expects raw RGBA frames on `stdin` (`input.kind == "scene"`).
pub async fn configure_pipeline(
    cmd: &mut Command,
    config: &AppConfig,
    encoder: RecordingEncoder,
    purpose: PipelinePurpose,
) -> Result<bool> {
    let (w, h) = config.encoding.parsed_resolution();
    let fps = config.encoding.clamped_fps();
    let mut needs_stdin_frames = false;
    let mut is_scene_input = false;

    let mut map_args: Vec<String> = match config.input.kind.as_str() {
        "scene" => {
            needs_stdin_frames = true;
            is_scene_input = true;
            let size = format!("{w}x{h}");
            let rate = fps.to_string();
            cmd.args([
                "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &size, "-r", &rate, "-i", "pipe:0",
            ]);
            audio::configure_scene_audio_inputs(cmd, &config.audio, 1, &config.encoding.ffmpeg_path)
        }
        "test" => {
            let size = format!("{w}x{h}");
            let rate = fps.to_string();
            let filter = format!("testsrc2=size={size}:rate={rate}");
            cmd.args([
                "-re",
                "-f",
                "lavfi",
                "-i",
                &filter,
                "-f",
                "lavfi",
                "-i",
                "anullsrc=channel_layout=stereo:sample_rate=48000",
            ]);
            vec![
                "-map".to_string(),
                "0:v".to_string(),
                "-map".to_string(),
                "1:a".to_string(),
            ]
        }
        "file" => {
            let path = config.input.url.trim();
            if path.is_empty() {
                return Err(anyhow!("input.url está vacío para kind=file"));
            }
            cmd.args(["-re", "-stream_loop", "-1", "-i", path]);
            vec![
                "-map".to_string(),
                "0:v".to_string(),
                "-map".to_string(),
                "0:a?".to_string(),
            ]
        }
        "rtmp" | "pull" => {
            let url = config.input.url.trim();
            if url.is_empty() {
                return Err(anyhow!("input.url está vacío para kind=rtmp"));
            }
            cmd.args(["-rw_timeout", "5000000", "-i", url]);
            vec![
                "-map".to_string(),
                "0:v".to_string(),
                "-map".to_string(),
                "0:a?".to_string(),
            ]
        }
        other => {
            return Err(anyhow!(
                "Tipo de entrada no soportado: '{other}'. Usa scene, test, file o rtmp."
            ));
        }
    };

    let video_scale = if is_scene_input {
        None
    } else {
        Some(scale_filter(w, h))
    };

    let has_filter_complex = map_args.iter().any(|a| a == "-filter_complex");
    let gpu = match encoder {
        RecordingEncoder::Cpu => None,
        RecordingEncoder::Gpu => {
            Some(detect_gpu_encoder_cached(&config.encoding.ffmpeg_path).await?)
        }
    };
    let constant_quality_recording = purpose == PipelinePurpose::Recording && gpu.is_none();

    // Apply VAAPI device BEFORE inputs? Actually ffmpeg accepts -vaapi_device before -c:v or globally.
    // If VAAPI + filter_complex are both active, merge video filter into filter_complex so FFmpeg doesn't reject -vf + -filter_complex.
    if let Some(GpuEncoder::Vaapi(ref device)) = gpu {
        cmd.arg("-vaapi_device").arg(device);
        let vaapi_vf = match video_scale {
            Some(ref s) => format!("{s},format=nv12,hwupload"),
            None => "format=nv12,hwupload".to_string(),
        };
        if has_filter_complex {
            if let Some(pos) = map_args.iter().position(|a| a == "-filter_complex") {
                if let Some(fc) = map_args.get_mut(pos + 1) {
                    *fc = format!("[0:v]{vaapi_vf}[vout];{fc}");
                }
            }
            if let Some(vmap_pos) = map_args.iter().position(|a| a == "0:v") {
                map_args[vmap_pos] = "[vout]".to_string();
            }
            cmd.args(&map_args);
        } else {
            cmd.args(&map_args);
            cmd.args(["-vf", &vaapi_vf]);
        }
        cmd.args(["-c:v", "h264_vaapi"]);
    } else {
        cmd.args(&map_args);
        if let Some(ref s) = video_scale {
            cmd.args(["-vf", s]);
        }
        match gpu {
            Some(GpuEncoder::Nvenc) => {
                let tune = match purpose {
                    PipelinePurpose::Stream => "ll",
                    PipelinePurpose::Recording => "hq",
                };
                cmd.args([
                    "-c:v",
                    "h264_nvenc",
                    "-preset",
                    "p4",
                    "-tune",
                    tune,
                    "-pix_fmt",
                    "yuv420p",
                ]);
            }
            Some(GpuEncoder::VideoToolbox) => {
                // allow_sw: si el frame no puede ir por GPU (p.ej. VMs),
                // VideoToolbox cae a software en vez de fallar.
                cmd.args([
                    "-c:v",
                    "h264_videotoolbox",
                    "-allow_sw",
                    "1",
                    "-pix_fmt",
                    "yuv420p",
                ]);
                if purpose == PipelinePurpose::Recording {
                    cmd.args(["-spatial_aq", "1"]);
                }
            }
            _ => {
                cmd.args([
                    "-c:v",
                    "libx264",
                    "-preset",
                    &config.encoding.preset,
                    "-pix_fmt",
                    "yuv420p",
                ]);
                if constant_quality_recording {
                    cmd.args(["-crf", "10"]);
                }
                if purpose == PipelinePurpose::Stream {
                    cmd.args(["-tune", "zerolatency"]);
                }
            }
        }
    }

    let gop = (fps * 2).to_string();
    let fps_str = fps.to_string();
    let bitrate = match purpose {
        PipelinePurpose::Stream => &config.encoding.video_bitrate,
        PipelinePurpose::Recording => &config.encoding.recording_video_bitrate,
    };
    let bufsize = double_bitrate(bitrate);
    // For recordings allow bitrate peaks up to the VBV buffer so complex
    // scenes keep quality; CPU recordings use CRF with the configured bitrate
    // as a ceiling, while streaming stays at a strict CBR for ingest.
    let maxrate = match purpose {
        PipelinePurpose::Stream => bitrate.to_string(),
        PipelinePurpose::Recording if constant_quality_recording => bitrate.to_string(),
        PipelinePurpose::Recording => bufsize.clone(),
    };

    if !constant_quality_recording {
        cmd.args(["-b:v", bitrate]);
    }
    cmd.args([
        "-maxrate",
        &maxrate,
        "-bufsize",
        &bufsize,
        "-g",
        &gop,
        "-r",
        &fps_str,
        "-c:a",
        "aac",
        "-b:a",
        &config.encoding.audio_bitrate,
        "-ar",
        "48000",
        "-ac",
        "2",
    ]);

    Ok(needs_stdin_frames)
}

pub fn scale_filter(w: u32, h: u32) -> String {
    format!(
        "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1"
    )
}

pub fn double_bitrate(br: &str) -> String {
    let trimmed = br.trim();
    if let Some(num) = trimmed
        .strip_suffix('k')
        .or_else(|| trimmed.strip_suffix('K'))
    {
        if let Ok(n) = num.parse::<u64>() {
            return format!("{}k", n * 2);
        }
    }
    if let Some(num) = trimmed
        .strip_suffix('m')
        .or_else(|| trimmed.strip_suffix('M'))
    {
        if let Ok(n) = num.parse::<u64>() {
            return format!("{}M", n * 2);
        }
    }
    if let Ok(n) = trimmed.parse::<u64>() {
        return (n * 2).to_string();
    }
    "9000k".to_string()
}

pub fn redact_line(line: &str) -> String {
    let mut out = line.to_string();
    for proto in ["rtmps://", "rtmp://"] {
        let mut search_from = 0;
        while let Some(pos) = out[search_from..].find(proto) {
            let start = search_from + pos;
            let end = out[start..]
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ']' || c == '[')
                .map(|i| start + i)
                .unwrap_or(out.len());
            let token = &out[start..end];
            if let Some(last_slash) = token.rfind('/') {
                let prefix = &token[..=last_slash];
                let redacted = format!("{prefix}****");
                out.replace_range(start..end, &redacted);
                search_from = start + redacted.len();
            } else {
                search_from = end;
            }
        }
    }
    out
}

pub struct ProcessController {
    pub pid: Option<u32>,
    stop_tx: Option<oneshot::Sender<oneshot::Sender<()>>>,
}

impl ProcessController {
    pub async fn stop(mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let (done_tx, done_rx) = oneshot::channel();
            if tx.send(done_tx).is_ok() {
                let _ = done_rx.await;
            }
        }
    }
}

pub fn spawn_managed_ffmpeg<FLog, FExit>(
    mut cmd: Command,
    needs_stdin_frames: bool,
    compositor: Option<Compositor>,
    canvas_size: (u32, u32),
    fps: u32,
    on_log: FLog,
    on_exit: FExit,
) -> Result<ProcessController>
where
    FLog: Fn(String) + Send + Sync + 'static,
    FExit: FnOnce(Option<String>) + Send + 'static,
{
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::piped());
    if needs_stdin_frames {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    cmd.kill_on_drop(true);

    let mut child = cmd.spawn().context("No se pudo iniciar ffmpeg")?;
    let pid = child.id();

    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                let safe = redact_line(&line);
                tracing::debug!(target: "ffmpeg", "{}", safe);
                on_log(safe);
            }
        });
    }

    let feeder_handle = if needs_stdin_frames {
        let stdin = child.stdin.take();
        let comp = compositor;
        Some(tokio::spawn(async move {
            if let (Some(mut writer), Some(comp)) = (stdin, comp) {
                let (w, h) = canvas_size;
                let frame_bytes = w as usize * h as usize * 4;
                let fallback_black = vec![0u8; frame_bytes];
                let mut interval =
                    tokio::time::interval(Duration::from_secs_f64(1.0 / fps.max(1) as f64));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

                loop {
                    interval.tick().await;
                    let maybe_frame = comp.latest_output();
                    let write_res = match maybe_frame {
                        Some(out)
                            if out.frame.width == w
                                && out.frame.height == h
                                && out.frame.data.len() >= frame_bytes =>
                        {
                            writer.write_all(&out.frame.data[..frame_bytes]).await
                        }
                        _ => writer.write_all(&fallback_black).await,
                    };
                    if write_res.is_err() {
                        break;
                    }
                }
            }
        }))
    } else {
        None
    };

    let (stop_tx, stop_rx) = oneshot::channel::<oneshot::Sender<()>>();
    tokio::spawn(async move {
        let exit_err = run_child_supervisor(child, pid, stop_rx, feeder_handle).await;
        on_exit(exit_err);
    });

    Ok(ProcessController {
        pid,
        stop_tx: Some(stop_tx),
    })
}

#[allow(unused_variables)] // pid solo se usa en Unix (SIGINT)
async fn run_child_supervisor(
    mut child: Child,
    pid: Option<u32>,
    stop_rx: oneshot::Receiver<oneshot::Sender<()>>,
    feeder: Option<tokio::task::JoinHandle<()>>,
) -> Option<String> {
    tokio::select! {
        status_res = child.wait() => {
            if let Some(f) = feeder { f.abort(); }
            match status_res {
                Ok(status) if status.success() => None,
                Ok(status) => Some(format!("ffmpeg terminó con estado {status}")),
                Err(e) => Some(format!("Error al esperar ffmpeg: {e}")),
            }
        }
        Ok(done_tx) = stop_rx => {
            if let Some(f) = feeder { f.abort(); }
            #[cfg(unix)]
            let msg = {
                if let Some(pid) = pid {
                    send_sigint(pid as i32);
                }
                let wait_res = tokio::time::timeout(Duration::from_secs(4), child.wait()).await;
                match wait_res {
                    Ok(Ok(_)) => None,
                    Ok(Err(e)) => {
                        let _ = child.kill().await;
                        Some(format!("Error al finalizar ffmpeg: {e}"))
                    }
                    Err(_) => {
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                        Some("ffmpeg tardó demasiado y se cerró a la fuerza.".to_string())
                    }
                }
            };
            // En Windows/macOS no hay SIGINT portable: se termina el proceso.
            #[cfg(not(unix))]
            let msg = {
                let _ = child.kill().await;
                let _ = child.wait().await;
                None
            };
            let _ = done_tx.send(());
            msg
        }
    }
}

#[cfg(unix)]
fn send_sigint(pid: i32) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    unsafe {
        let _ = kill(pid, 2);
    }
}
