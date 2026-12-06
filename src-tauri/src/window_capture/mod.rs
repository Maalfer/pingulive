#[cfg(target_os = "windows")]
pub(crate) mod ffmpeg;
#[cfg(target_os = "macos")]
pub(crate) mod ffmpeg;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod sck;

#[cfg(target_os = "macos")]
pub(crate) struct MacosDisplay {
    pub id: u32,
    pub width: u32,
    pub height: u32,
}

#[cfg(target_os = "macos")]
pub(crate) fn list_macos_displays() -> Vec<MacosDisplay> {
    sck::list_displays()
        .into_iter()
        .map(|display| MacosDisplay {
            id: display.id,
            width: display.width,
            height: display.height,
        })
        .collect()
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
use anyhow::anyhow;
#[cfg(target_os = "windows")]
use anyhow::Context;
use anyhow::Result;
use std::sync::atomic::AtomicU32;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use std::thread::JoinHandle;

#[derive(Debug, Clone)]
pub struct RawVideoFrame {
    pub width: u32,
    pub height: u32,
    pub data: Arc<Vec<u8>>, // RGBA8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureKind {
    Window,
    Monitor,
}

pub type FrameCallback = Arc<dyn Fn(RawVideoFrame) + Send + Sync>;
pub type EndedCallback = Box<dyn FnOnce() + Send>;

/// Everything the platform backend needs to start a capture session.
#[derive(Debug, Clone)]
#[allow(dead_code)] // window_title/device/ffmpeg_path solo se usan en Windows y macOS
pub struct CaptureRequest {
    pub kind: CaptureKind,
    pub output_size: (u32, u32),
    pub restore_token: Option<String>,
    /// Window title for `kind == Window` on Windows (gdigrab `title=`).
    pub window_title: Option<String>,
    /// Monitor/screen selector: ScreenCaptureKit display ID on macOS.
    pub device: Option<String>,
    pub ffmpeg_path: Option<String>,
}

impl Default for CaptureRequest {
    fn default() -> Self {
        Self {
            kind: CaptureKind::Monitor,
            output_size: (1920, 1080),
            restore_token: None,
            window_title: None,
            device: None,
            ffmpeg_path: None,
        }
    }
}

enum Backend {
    #[cfg(target_os = "linux")]
    Portal(linux::PortalCapture),
    /// Captura en hilo propio: ffmpeg (Win/macOS pantalla) o ScreenCaptureKit (macOS ventana).
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    Worker {
        cancelled: Arc<AtomicBool>,
        _worker: JoinHandle<()>,
    },
}

pub struct CaptureHandle {
    backend: Backend,
    pub restore_token: Option<String>,
}

impl CaptureHandle {
    pub fn cancel(&self) {
        match &self.backend {
            #[cfg(target_os = "linux")]
            Backend::Portal(p) => p.cancel(),
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            Backend::Worker { cancelled, .. } => cancelled.store(true, Ordering::Release),
        }
    }

    pub async fn close(&self) -> Result<()> {
        match &self.backend {
            #[cfg(target_os = "linux")]
            Backend::Portal(p) => p.close().await,
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            Backend::Worker { .. } => Ok(()),
        }
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Starts a screen/window capture session using the best backend for this OS.
pub async fn start_capture(
    req: CaptureRequest,
    fps_limit: Arc<AtomicU32>,
    on_frame: FrameCallback,
    on_ended: EndedCallback,
) -> Result<CaptureHandle> {
    let kind = req.kind;

    #[cfg(target_os = "linux")]
    {
        let capture = linux::start(
            kind,
            req.restore_token.clone(),
            fps_limit,
            on_frame,
            on_ended,
        )
        .await?;
        return Ok(CaptureHandle {
            restore_token: capture.restore_token.clone(),
            backend: Backend::Portal(capture),
        });
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        // ScreenCaptureKit captures windows and displays on macOS.
        #[cfg(target_os = "macos")]
        {
            if kind == CaptureKind::Window {
                return start_sck_capture(req, fps_limit, on_frame, on_ended);
            }
            // Keep a fallback callback in case ScreenCaptureKit fails before the worker starts.
            let on_ended = Arc::new(std::sync::Mutex::new(Some(on_ended)));
            let on_ended_for_sck: EndedCallback = {
                let on_ended = Arc::clone(&on_ended);
                Box::new(move || {
                    if let Ok(mut guard) = on_ended.lock() {
                        if let Some(cb) = guard.take() { cb(); }
                    }
                })
            };
            match start_sck_display_capture(
                req.clone(),
                Arc::clone(&fps_limit),
                Arc::clone(&on_frame),
                on_ended_for_sck,
            ) {
                Ok(handle) => return Ok(handle),
                Err(err) => {
                    tracing::warn!(
                        "Captura de pantalla vía ScreenCaptureKit falló ({err:#}); probando ffmpeg/avfoundation"
                    );
                    let on_ended_retry: EndedCallback = Box::new(move || {
                        if let Ok(mut guard) = on_ended.lock() {
                            if let Some(cb) = guard.take() {
                                cb();
                            }
                        }
                    });
                    return start_ffmpeg_capture(req, kind, fps_limit, on_frame, on_ended_retry);
                }
            }
        }
        #[cfg(target_os = "windows")]
        start_ffmpeg_capture(req, kind, fps_limit, on_frame, on_ended)
    }
}

/// Arranca la captura de una ventana de macOS con ScreenCaptureKit.
/// `window_title` transporta el CGWindowID elegido en el selector.
#[cfg(target_os = "macos")]
fn start_sck_capture(
    req: CaptureRequest,
    fps_limit: Arc<AtomicU32>,
    on_frame: FrameCallback,
    on_ended: EndedCallback,
) -> Result<CaptureHandle> {
    let raw = req
        .window_title
        .as_deref()
        .or(req.device.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Selecciona primero una ventana para capturar en macOS"))?;
    let window_id: u32 = raw
        .parse()
        .map_err(|_| anyhow!("ID de ventana de macOS no válido: '{raw}'"))?;

    let cancelled = Arc::new(AtomicBool::new(false));
    let fps = fps_limit.load(Ordering::Relaxed).clamp(1, 60);
    let (max_width, max_height) = req.output_size;
    let worker = sck::start(
        window_id,
        fps,
        max_width,
        max_height,
        on_frame,
        on_ended,
        Arc::clone(&cancelled),
    );
    Ok(CaptureHandle {
        restore_token: None,
        backend: Backend::Worker {
            cancelled,
            _worker: worker,
        },
    })
}

#[cfg(target_os = "macos")]
fn start_sck_display_capture(
    req: CaptureRequest,
    fps_limit: Arc<AtomicU32>,
    on_frame: FrameCallback,
    on_ended: EndedCallback,
) -> Result<CaptureHandle> {
    let displays = sck::list_displays();
    if displays.is_empty() {
        return Err(anyhow!(
            "ScreenCaptureKit no encontró pantallas capturables; comprueba el permiso de grabación de pantalla"
        ));
    }

    let requested = req
        .device
        .as_deref()
        .or(req.window_title.as_deref())
        .and_then(|id| id.trim().parse::<u32>().ok());
    let display_id = requested
        .filter(|id| displays.iter().any(|display| display.id == *id))
        .or_else(|| {
            if requested.is_some() {
                tracing::warn!(
                    "La pantalla guardada no existe en ScreenCaptureKit; se usará la pantalla principal"
                );
            }
            displays.first().map(|display| display.id)
        })
        .ok_or_else(|| anyhow!("ScreenCaptureKit no encontró una pantalla capturable"))?;

    let cancelled = Arc::new(AtomicBool::new(false));
    let fps = fps_limit.load(Ordering::Relaxed).clamp(1, 60);
    let (max_width, max_height) = req.output_size;
    let worker = sck::start_display(
        display_id,
        fps,
        max_width,
        max_height,
        on_frame,
        on_ended,
        Arc::clone(&cancelled),
    );
    Ok(CaptureHandle {
        restore_token: None,
        backend: Backend::Worker {
            cancelled,
            _worker: worker,
        },
    })
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn start_ffmpeg_capture(
    req: CaptureRequest,
    kind: CaptureKind,
    fps_limit: Arc<AtomicU32>,
    on_frame: FrameCallback,
    on_ended: EndedCallback,
) -> Result<CaptureHandle> {
    let ffmpeg_path = req
        .ffmpeg_path
        .clone()
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| "ffmpeg".to_string());
    let ffmpeg_path = crate::paths::resolve_ffmpeg(&ffmpeg_path);
    let fps = fps_limit.load(Ordering::Relaxed).clamp(1, 60);

    #[cfg(target_os = "windows")]
    let (input_args, width, height) = build_capture_args_windows(&ffmpeg_path, &req, kind, fps)?;
    #[cfg(target_os = "macos")]
    let (input_args, width, height) = build_capture_args_macos(&ffmpeg_path, &req, kind, fps)?;

    let cancelled = Arc::new(AtomicBool::new(false));
    let worker = ffmpeg::spawn(
        ffmpeg_path,
        input_args,
        width,
        height,
        fps_limit,
        on_frame,
        on_ended,
        Arc::clone(&cancelled),
    );
    Ok(CaptureHandle {
        restore_token: None,
        backend: Backend::Worker {
            cancelled,
            _worker: worker,
        },
    })
}

#[cfg(target_os = "windows")]
fn build_capture_args_windows(
    ffmpeg_path: &str,
    req: &CaptureRequest,
    kind: CaptureKind,
    fps: u32,
) -> Result<(Vec<String>, u32, u32)> {
    match kind {
        CaptureKind::Monitor => {
            let (_x, _y, w, h) =
                crate::compositor::windows_virtual_screen().unwrap_or((0, 0, 1920, 1080));
            let (ow, oh) = ffmpeg::capped_even_dims(w, h, 1920, 1080);
            Ok((
                vec![
                    "-f".into(),
                    "gdigrab".into(),
                    "-framerate".into(),
                    fps.to_string(),
                    "-i".into(),
                    "desktop".into(),
                    "-vf".into(),
                    format!("scale={ow}:{oh}"),
                ],
                ow,
                oh,
            ))
        }
        CaptureKind::Window => {
            let title = req
                .window_title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or_else(|| {
                    anyhow!("Selecciona primero una ventana para capturar en Windows")
                })?;
            let probe_args = vec![
                "-f".into(),
                "gdigrab".into(),
                "-framerate".into(),
                fps.to_string(),
                "-i".into(),
                format!("title=\"{title}\""),
            ];
            let (pw, ph) = ffmpeg::probe_video_dims(ffmpeg_path, &probe_args)
                .context("No se pudo capturar la ventana seleccionada")?;
            let (ow, oh) = ffmpeg::capped_even_dims(pw, ph, 1920, 1080);
            let mut args = probe_args;
            args.extend(["-vf".into(), format!("scale={ow}:{oh}")]);
            Ok((args, ow, oh))
        }
    }
}


#[cfg(target_os = "macos")]
pub(crate) fn preferred_avfoundation_pixel_format(ffmpeg_path: &str, screen_index: &str) -> Option<String> {
    // Probe briefly to discover supported pixel formats for this screen device.
    let output = std::process::Command::new(ffmpeg_path)
        .args([
            "-hide_banner",
            "-f", "avfoundation",
            "-framerate", "30",
            "-i", &format!("{screen_index}:none"),
            "-t", "0.1",
            "-f", "null",
            "-",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .ok()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut supported: Vec<String> = Vec::new();
    let mut in_list = false;
    for line in stderr.lines() {
        let line = line.trim();
        if line.contains("Supported pixel formats:") {
            in_list = true;
            continue;
        }
        if in_list {
            // lines look like "[avfoundation @ ...]   uyvy422" or "  uyvy422"
            if let Some(tok) = line.split_whitespace().last() {
                let tok = tok.trim().to_string();
                if tok.is_empty() || tok.contains('[') || tok.contains(':') {
                    // stop when format list ends
                    if !supported.is_empty() { break; }
                    continue;
                }
                // keep plausible pixel format tokens
                if tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    supported.push(tok);
                }
            }
        }
    }
    // Prefer formats ffmpeg can convert easily to rgba downstream.
    for pref in ["nv12", "0rgb", "bgr0", "uyvy422", "yuyv422"] {
        if supported.iter().any(|s| s == pref) {
            return Some(pref.to_string());
        }
    }
    supported.into_iter().next().or_else(|| Some("nv12".to_string()))
}

#[cfg(target_os = "macos")]
fn build_capture_args_macos(
    ffmpeg_path: &str,
    req: &CaptureRequest,
    kind: CaptureKind,
    fps: u32,
) -> Result<(Vec<String>, u32, u32)> {
    match kind {
        CaptureKind::Monitor => {
            // Prefer the "Capture screen N" AVFoundation video device.
            let screen_index = crate::macos_avfoundation::list_devices(ffmpeg_path)
                .ok()
                .and_then(|out| {
                    let devices = crate::macos_avfoundation::parse_video_devices(&out);
                    // If a specific display was requested, try to map by order.
                    if let Some(requested) = req.device.as_deref().and_then(|d| d.trim().parse::<u32>().ok()) {
                        // If requested looks like an AVFoundation index, use it directly.
                        if devices.iter().any(|(idx, _)| *idx == requested) {
                            return Some(requested.to_string());
                        }
                        // Otherwise map display ordinal (SCK display id not usable here) -> Capture screen N.
                        let displays = sck::list_displays();
                        if let Some(pos) = displays.iter().position(|d| d.id == requested) {
                            let needle = format!("Capture screen {pos}");
                            if let Some((idx, _)) = devices.iter().find(|(_, name)| name.contains(&needle)) {
                                return Some(idx.to_string());
                            }
                        }
                    }
                    devices
                        .into_iter()
                        .find(|(_, name)| name.starts_with("Capture screen"))
                        .map(|(idx, _)| idx.to_string())
                })
                .unwrap_or_else(|| "1".to_string());

            let (w, h) = req.output_size;
            let (ow, oh) = ffmpeg::capped_even_dims(w.max(2), h.max(2), 3840, 2160);
            // avfoundation screen capture commonly rejects default yuv420p; pick a supported pixel format.
            let pixel_format = preferred_avfoundation_pixel_format(ffmpeg_path, &screen_index)
                .unwrap_or_else(|| "nv12".to_string());
            let mut args: Vec<String> = vec![
                "-f".into(),
                "avfoundation".into(),
                "-pixel_format".into(),
                pixel_format,
                "-capture_cursor".into(),
                "1".into(),
                "-capture_mouse_clicks".into(),
                "1".into(),
                "-framerate".into(),
                fps.to_string(),
            ];
            args.extend([
                "-i".into(),
                format!("{screen_index}:none"),
                "-vf".into(),
                format!("scale={ow}:{oh}"),
            ]);
            Ok((args, ow, oh))
        }
        CaptureKind::Window => Err(anyhow!(
            "La captura de ventana en macOS usa ScreenCaptureKit; usa la lista de ventanas"
        )),
    }
}
/// Information for the window picker UI.
#[derive(Debug, Clone, serde::Serialize)]
pub struct WindowPickerInfo {
    /// "portal" (Linux/XDG picker), "list" (in-app list, Windows) or "unsupported".
    pub mode: String,
    pub windows: Vec<WindowEntry>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct WindowEntry {
    /// Window title used by gdigrab `title=` on Windows.
    pub id: String,
    pub title: String,
}

pub fn window_picker_info() -> WindowPickerInfo {
    #[cfg(target_os = "windows")]
    {
        let windows = list_windows_windows()
            .into_iter()
            .map(|(title, _hwnd)| WindowEntry {
                id: title.clone(),
                title,
            })
            .collect();
        return WindowPickerInfo {
            mode: "list".to_string(),
            windows,
        };
    }
    #[cfg(target_os = "linux")]
    {
        return WindowPickerInfo {
            mode: "portal".to_string(),
            windows: Vec::new(),
        };
    }
    #[cfg(target_os = "macos")]
    {
        let windows = sck::list_windows()
            .into_iter()
            .map(|w| WindowEntry {
                id: w.id.to_string(),
                title: if w.owner.is_empty() {
                    w.title
                } else {
                    format!("{} — {}", w.owner, w.title)
                },
            })
            .collect();
        return WindowPickerInfo {
            mode: "list".to_string(),
            windows,
        };
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        WindowPickerInfo {
            mode: "unsupported".to_string(),
            windows: Vec::new(),
        }
    }
}

/// Lists visible top-level windows on Windows as `(title, hwnd)`.
#[cfg(target_os = "windows")]
fn list_windows_windows() -> Vec<(String, String)> {
    let script = r#"
$src = @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class WE {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lp);
  [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
}
'@
Add-Type -TypeDefinition $src
[WE]::EnumWindows({ param($h,$l)
  if ([WE]::IsWindowVisible($h)) {
    $sb = New-Object System.Text.StringBuilder 512
    [void][WE]::GetWindowText($h,$sb,512)
    $t = $sb.ToString().Trim()
    if ($t.Length -gt 0) { Write-Output ("{0}`t{1}" -f $h, $t) }
  }
  return $true
}, [IntPtr]::Zero)
"#;
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (hwnd, title) = line.split_once('\t')?;
            let title = title.trim().to_string();
            if title.is_empty() {
                return None;
            }
            Some((title, hwnd.trim().to_string()))
        })
        .collect()
}
