#[cfg(any(target_os = "windows", target_os = "macos"))]
use super::{EndedCallback, FrameCallback, RawVideoFrame};
#[cfg(any(target_os = "windows", target_os = "macos"))]
use anyhow::{anyhow, Context, Result};
#[cfg(any(target_os = "windows", target_os = "macos"))]
use image::GenericImageView;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use std::process::Stdio;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
#[cfg(any(target_os = "windows", target_os = "macos"))]
use std::sync::Arc;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use std::thread::JoinHandle;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use std::time::{Duration, Instant};
#[cfg(any(target_os = "windows", target_os = "macos"))]
use tokio::io::AsyncReadExt;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use tokio::process::Command;

/// Runs `ffmpeg` producing raw RGBA frames on stdout and forwards them to `on_frame`.
/// Calls `on_ended` once if ffmpeg exits unexpectedly. `cancelled` stops the loop.
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn spawn(
    ffmpeg_path: String,
    input_args: Vec<String>,
    width: u32,
    height: u32,
    fps_limit: Arc<AtomicU32>,
    on_frame: FrameCallback,
    on_ended: EndedCallback,
    cancelled: Arc<AtomicBool>,
) -> JoinHandle<()> {
    let frame_bytes = width as usize * height as usize * 4;
    let rt = match tokio::runtime::Handle::try_current() {
        Ok(h) => h,
        Err(_) => {
            tracing::error!("start_capture debe invocarse dentro del runtime de Tokio");
            return std::thread::spawn(move || on_ended());
        }
    };
    std::thread::Builder::new()
        .name("pingulive-ffmpeg-capture".to_string())
        .spawn(move || {
            run(
                ffmpeg_path,
                input_args,
                width,
                height,
                frame_bytes,
                fps_limit,
                on_frame,
                Some(on_ended),
                cancelled,
                rt,
            );
        })
        .expect("no se pudo crear el hilo de captura ffmpeg")
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn run(
    ffmpeg_path: String,
    input_args: Vec<String>,
    width: u32,
    height: u32,
    frame_bytes: usize,
    fps_limit: Arc<AtomicU32>,
    on_frame: FrameCallback,
    mut on_ended: Option<EndedCallback>,
    cancelled: Arc<AtomicBool>,
    rt: tokio::runtime::Handle,
) {
    if frame_bytes == 0 {
        if let Some(cb) = on_ended.take() {
            cb();
        }
        return;
    }

    rt.block_on(async move {
        while !cancelled.load(Ordering::Acquire) {
            let mut cmd = Command::new(&ffmpeg_path);
            cmd.args(["-hide_banner", "-loglevel", "error"]);
            cmd.args(&input_args);
            cmd.args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]);
            cmd.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);

            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!("No se pudo iniciar ffmpeg de captura: {e}");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
            };
            if let Some(stderr) = child.stderr.take() {
                tokio::spawn(async move {
                    use tokio::io::AsyncBufReadExt;
                    let mut lines = tokio::io::BufReader::new(stderr).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        tracing::warn!("ffmpeg-capture: {line}");
                    }
                });
            }
            let Some(mut stdout) = child.stdout.take() else {
                break;
            };

            let mut buf = vec![0u8; frame_bytes];
            let mut last_frame = Instant::now() - Duration::from_secs(1);
            loop {
                if cancelled.load(Ordering::Acquire) {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    return;
                }
                match stdout.read_exact(&mut buf).await {
                    Ok(_) => {
                        let fps = fps_limit.load(Ordering::Relaxed).clamp(1, 60);
                        if last_frame.elapsed() < Duration::from_secs_f64(1.0 / fps as f64) {
                            continue;
                        }
                        last_frame = Instant::now();
                        (on_frame)(RawVideoFrame {
                            width,
                            height,
                            data: Arc::new(buf.clone()),
                        });
                    }
                    Err(_) => break,
                }
            }
            let _ = child.wait().await;
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            // ffmpeg exited unexpectedly: notify once and stop.
            if let Some(cb) = on_ended.take() {
                cb();
            }
            return;
        }
    });
}

/// Probes the output frame size of an ffmpeg capture command by grabbing a
/// single PNG frame through `image2pipe`.
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn probe_video_dims(ffmpeg_path: &str, input_args: &[String]) -> Result<(u32, u32)> {
    let output = tokio::task::block_in_place(|| {
        std::process::Command::new(ffmpeg_path)
            .args(["-hide_banner", "-loglevel", "error"])
            .args(input_args)
            .args(["-frames:v", "1", "-f", "image2pipe", "-vcodec", "png", "-"])
            .stdin(Stdio::null())
            .output()
    });
    let output = output.with_context(|| format!("No se pudo ejecutar ffmpeg ({ffmpeg_path})"))?;
    if !output.status.success() {
        return Err(anyhow!(
            "ffmpeg no pudo capturar un fotograma de prueba: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let img = image::load_from_memory(&output.stdout)
        .context("No se pudo decodificar el fotograma de prueba")?;
    Ok(img.dimensions())
}

/// Even dimensions capped to `max_w`/`max_h`, preserving aspect ratio.
pub fn capped_even_dims(width: u32, height: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (max_w.min(1920), max_h.min(1080));
    }
    let scale = (max_w as f64 / width as f64)
        .min(max_h as f64 / height as f64)
        .min(1.0);
    let w = ((width as f64 * scale).round() as u32).max(2) / 2 * 2;
    let h = ((height as f64 * scale).round() as u32).max(2) / 2 * 2;
    (w.max(2), h.max(2))
}

#[cfg(test)]
mod tests {
    use super::capped_even_dims;

    #[test]
    fn preserves_retina_capture_pixels_when_output_is_4k() {
        assert_eq!(capped_even_dims(3024, 1964, 3840, 2160), (3024, 1964));
        assert_eq!(capped_even_dims(3024, 1964, 1920, 1080), (1662, 1080));
    }
}
