//! Browser source: renders a web page in headless Chromium and streams
//! CDP screencast frames (JPEG) decoded to RGBA for the compositor.
//! Works identically on Linux, Windows and macOS as long as a
//! Chromium-based browser (Chrome, Edge, Brave, Chromium...) is installed.

use crate::compositor::FrameSlot;
use crate::window_capture::RawVideoFrame;
use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio_tungstenite::tungstenite::Message;

const RENDER_W: u32 = 1280;
const RENDER_H: u32 = 720;
const MAX_EMIT_INTERVAL: Duration = Duration::from_millis(33); // ~30 fps cap
const CANCEL_POLL: Duration = Duration::from_millis(200);
const DEFAULT_URL: &str = "about:blank";

static SESSION_SEQ: AtomicU64 = AtomicU64::new(0);

/// Producer entry point: keeps a headless browser alive and forwards
/// screencast frames into `slot` until `cancelled` is set. Relaunches the
/// browser if it crashes, mirroring the ffmpeg producers' resilience.
pub async fn run(slot: FrameSlot, url: String, cancelled: Arc<AtomicBool>) {
    let Some(browser) = find_browser() else {
        tracing::warn!(
            "Fuente de navegador sin navegador Chromium disponible \
             (instala Chrome/Edge/Chromium o define PINGULIVE_BROWSER)"
        );
        return;
    };
    let url = normalize_url(&url);
    while !cancelled.load(Ordering::Acquire) {
        if session_once(&browser, &slot, &url, &cancelled).await.is_err() {
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            tracing::warn!("Sesión de navegador falló; reintentando en 2s");
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
}

fn normalize_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return DEFAULT_URL.to_string();
    }
    if trimmed.contains("://") || trimmed.starts_with("about:") || trimmed.starts_with("data:") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    }
}

async fn session_once(
    browser: &str,
    slot: &FrameSlot,
    url: &str,
    cancelled: &Arc<AtomicBool>,
) -> Result<()> {
    let seq = SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
    let profile_dir = std::env::temp_dir().join(format!(
        "pingulive-browser-{}-{seq}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&profile_dir);

    let mut child = spawn_browser(browser, &profile_dir, url)?;
    let result = drive_session(&mut child, &profile_dir, slot, url, cancelled).await;

    let _ = child.start_kill();
    let _ = child.wait().await;
    let _ = std::fs::remove_dir_all(&profile_dir);
    result
}

fn spawn_browser(browser: &str, profile_dir: &PathBuf, url: &str) -> Result<Child> {
    let mut args: Vec<String> = vec![
        "--headless=new".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-extensions".into(),
        "--disable-background-timer-throttling".into(),
        "--disable-renderer-backgrounding".into(),
        "--disable-backgrounding-occluded-windows".into(),
        "--autoplay-policy=no-user-gesture-required".into(),
        "--hide-scrollbars".into(),
        "--mute-audio".into(),
        "--force-device-scale-factor=1".into(),
        format!("--user-data-dir={}", profile_dir.display()),
        "--remote-debugging-port=0".into(),
        "--remote-debugging-address=127.0.0.1".into(),
        format!("--window-size={RENDER_W},{RENDER_H}"),
    ];
    #[cfg(target_os = "linux")]
    args.push("--no-sandbox".into());
    args.push(url.to_string());

    Command::new(browser)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("No se pudo iniciar el navegador ({browser})"))
}

/// Waits for DevToolsActivePort, connects to the browser-level CDP socket,
/// attaches to the page target and pumps screencast frames into `slot`.
async fn drive_session(
    child: &mut Child,
    profile_dir: &PathBuf,
    slot: &FrameSlot,
    url: &str,
    cancelled: &Arc<AtomicBool>,
) -> Result<()> {
    let ws_url = wait_devtools_ws(profile_dir, child).await?;
    let stream = TcpStream::connect(ws_url_socket_addr(&ws_url)?)
        .await
        .context("No se pudo conectar al socket de DevTools")?;
    let (mut ws, _) = tokio_tungstenite::client_async(&ws_url, stream)
        .await
        .context("Handshake WebSocket con DevTools falló")?;

    // 1) Find the page target and attach (flatten mode gives us a sessionId).
    let targets = send_cmd(&mut ws, 1, "Target.getTargets", json!({}), None).await?;
    let page_target = targets
        .get("result")
        .and_then(|r| r.get("targetInfos"))
        .and_then(|t| t.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|t| {
                    t.get("type").and_then(|v| v.as_str()) == Some("page")
                        && t.get("url")
                            .and_then(|v| v.as_str())
                            .is_some_and(|u| !u.is_empty() && u != "about:blank")
                })
                .or_else(|| {
                    arr.iter()
                        .find(|t| t.get("type").and_then(|v| v.as_str()) == Some("page"))
                })
        })
        .and_then(|t| t.get("targetId"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| anyhow!("El navegador no expuso ninguna página"))?;

    let attach = send_cmd(
        &mut ws,
        2,
        "Target.attachToTarget",
        json!({ "targetId": page_target, "flatten": true }),
        None,
    )
    .await?;
    let session_id = attach
        .get("result")
        .and_then(|r| r.get("sessionId"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| anyhow!("No se pudo adjuntar a la página"))?;

    // 2) Page domain setup + screencast.
    send_cmd(&mut ws, 3, "Page.enable", json!({}), Some(&session_id)).await?;
    send_cmd(
        &mut ws,
        4,
        "Emulation.setDeviceMetricsOverride",
        json!({
            "width": RENDER_W,
            "height": RENDER_H,
            "deviceScaleFactor": 1,
            "mobile": false,
        }),
        Some(&session_id),
    )
    .await?;
    send_cmd(
        &mut ws,
        5,
        "Page.navigate",
        json!({ "url": url }),
        Some(&session_id),
    )
    .await?;
    send_cmd(
        &mut ws,
        6,
        "Page.startScreencast",
        json!({
            "format": "jpeg",
            "quality": 80,
            "maxWidth": RENDER_W,
            "maxHeight": RENDER_H,
            "everyNthFrame": 1,
        }),
        Some(&session_id),
    )
    .await?;

    let mut next_id: u64 = 100;
    let mut last_emit = Instant::now() - MAX_EMIT_INTERVAL;

    loop {
        tokio::select! {
            _ = tokio::time::sleep(CANCEL_POLL) => {
                if cancelled.load(Ordering::Acquire) {
                    return Ok(());
                }
            }
            status = child.wait() => {
                let _ = status;
                return Err(anyhow!("El proceso del navegador terminó"));
            }
            msg = ws.next() => {
                let Some(msg) = msg else {
                    return Err(anyhow!("Conexión DevTools cerrada"));
                };
                let msg = match msg {
                    Ok(m) => m,
                    Err(e) => return Err(anyhow!("Error WebSocket DevTools: {e}")),
                };
                let Message::Text(text) = msg else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };

                if v.get("method").and_then(|m| m.as_str()) == Some("Page.screencastFrame") {
                    let params = v.get("params").cloned().unwrap_or(Value::Null);
                    if let Some(b64) = params.get("data").and_then(|d| d.as_str()) {
                        if let Ok(jpeg) = B64.decode(b64) {
                            if let Ok(img) = image::load_from_memory(&jpeg) {
                                let rgba = img.to_rgba8();
                                let (w, h) = rgba.dimensions();
                                if last_emit.elapsed() >= MAX_EMIT_INTERVAL {
                                    last_emit = Instant::now();
                                    let frame = RawVideoFrame {
                                        width: w,
                                        height: h,
                                        data: Arc::new(rgba.into_raw()),
                                    };
                                    if let Ok(mut guard) = slot.write() {
                                        *guard = Some(frame);
                                    }
                                }
                            }
                        }
                    }
                    // Always ack so Chrome keeps sending frames.
                    let ack = json!({
                        "id": next_id,
                        "method": "Page.screencastFrameAck",
                        "params": { "sessionId": session_id },
                    });
                    next_id += 1;
                    let _ = ws
                        .send(Message::Text(ack.to_string().into()))
                        .await;
                }
            }
        }
    }
}

/// Sends a CDP command and waits for its response (used during setup).
async fn send_cmd(
    ws: &mut tokio_tungstenite::WebSocketStream<TcpStream>,
    id: u64,
    method: &str,
    params: Value,
    session_id: Option<&str>,
) -> Result<Value> {
    let mut msg = json!({ "id": id, "method": method, "params": params });
    if let Some(sid) = session_id {
        msg["sessionId"] = Value::String(sid.to_string());
    }
    ws.send(Message::Text(msg.to_string().into()))
        .await
        .context("No se pudo enviar comando CDP")?;

    loop {
        let Some(m) = ws.next().await else {
            return Err(anyhow!("Conexión DevTools cerrada durante el handshake"));
        };
        let m = m.context("Error WebSocket durante handshake CDP")?;
        let Message::Text(text) = m else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if v.get("id").and_then(|i| i.as_u64()) == Some(id) {
            if let Some(err) = v.get("error") {
                return Err(anyhow!("CDP {method} falló: {err}"));
            }
            return Ok(v);
        }
    }
}

/// Polls `<profile>/DevToolsActivePort` until Chrome writes it.
async fn wait_devtools_ws(profile_dir: &PathBuf, child: &mut Child) -> Result<String> {
    let port_file = profile_dir.join("DevToolsActivePort");
    for _ in 0..150 {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return Err(anyhow!("El navegador terminó antes de exponer DevTools"));
        }
        if let Ok(content) = std::fs::read_to_string(&port_file) {
            let mut lines = content.lines();
            if let (Some(port), Some(path)) = (lines.next(), lines.next()) {
                let port = port.trim();
                let path = path.trim();
                if !port.is_empty() && !path.is_empty() {
                    return Ok(format!("ws://127.0.0.1:{port}{path}"));
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(anyhow!("El navegador no expuso DevTools a tiempo"))
}

/// Extracts `host:port` from a `ws://` URL for TcpStream::connect.
fn ws_url_socket_addr(url: &str) -> Result<String> {
    let rest = url
        .strip_prefix("ws://")
        .ok_or_else(|| anyhow!("URL DevTools no es ws://"))?;
    let authority = rest.split('/').next().unwrap_or(rest);
    Ok(authority.to_string())
}

// ============================================================
// Browser binary discovery
// ============================================================

fn find_browser() -> Option<String> {
    if let Ok(custom) = std::env::var("PINGULIVE_BROWSER") {
        let custom = custom.trim();
        if !custom.is_empty() && std::path::Path::new(custom).exists() {
            return Some(custom.to_string());
        }
    }

    #[cfg(target_os = "windows")]
    let names: &[&str] = &[
        "msedge", "chrome", "brave", "chromium", "vivaldi", "opera", "google-chrome",
    ];
    #[cfg(target_os = "macos")]
    let names: &[&str] = &[
        "google-chrome", "chromium", "microsoft-edge", "brave-browser", "vivaldi", "opera",
    ];
    #[cfg(target_os = "linux")]
    let names: &[&str] = &[
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
        "microsoft-edge-stable",
        "brave-browser",
        "brave",
        "vivaldi-stable",
        "vivaldi",
        "opera",
    ];

    for name in names {
        if let Some(found) = find_in_path(name) {
            return Some(found);
        }
    }

    #[cfg(target_os = "macos")]
    {
        let apps = [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Vivaldi.app/Contents/MacOS/Vivaldi",
            "/Applications/Opera.app/Contents/MacOS/Opera",
        ];
        for app in apps {
            if std::path::Path::new(app).exists() {
                return Some(app.to_string());
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        let roots = [
            std::env::var("ProgramFiles").unwrap_or_default(),
            std::env::var("ProgramFiles(x86)").unwrap_or_default(),
            std::env::var("LOCALAPPDATA").unwrap_or_default(),
        ];
        let rels = [
            r"Google\Chrome\Application\chrome.exe",
            r"Chromium\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
            r"Vivaldi\Application\vivaldi.exe",
            r"Opera\opera.exe",
        ];
        for root in roots {
            if root.is_empty() {
                continue;
            }
            for rel in rels {
                let p = PathBuf::from(&root).join(rel);
                if p.is_file() {
                    return Some(p.to_string_lossy().to_string());
                }
            }
        }
    }

    None
}

fn find_in_path(name: &str) -> Option<String> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().to_string());
        }
        #[cfg(target_os = "windows")]
        {
            let with_exe = dir.join(format!("{name}.exe"));
            if with_exe.is_file() {
                return Some(with_exe.to_string_lossy().to_string());
            }
        }
    }
    None
}
