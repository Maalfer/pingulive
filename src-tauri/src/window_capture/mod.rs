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
            return start_sck_display_capture(req, fps_limit, on_frame, on_ended);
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

#[cfg(target_os = "windows")]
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
    let fps = fps_limit.load(Ordering::Relaxed).clamp(1, 60);

    let (input_args, width, height) = build_capture_args(&ffmpeg_path, &req, kind, fps)?;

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
fn build_capture_args(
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
