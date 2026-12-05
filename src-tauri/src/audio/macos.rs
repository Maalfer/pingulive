//! macOS audio: AVFoundation devices (mic and any system-audio device such as BlackHole).

use super::{update_levels, AudioDevice, AudioLevelsSnapshot};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

fn avfoundation_audio_devices(ffmpeg_path: &str) -> Vec<(u32, String)> {
    let output = match std::process::Command::new(ffmpeg_path)
        .args(["-hide_banner", "-f", "avfoundation", "-list_devices", "true", "-i", ""])
        .output()
    {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
        _ => return Vec::new(),
    };
    let mut devices = Vec::new();
    let mut in_audio = false;
    for line in output.lines() {
        let line = line.trim();
        if line.contains("audio devices") {
            in_audio = true;
            continue;
        }
        if line.contains("video devices") {
            in_audio = false;
            continue;
        }
        if !in_audio {
            continue;
        }
        // Format: [AVFoundation indev @ ...] [N] Device Name
        let Some(bracket) = line.rfind('[') else {
            continue;
        };
        let rest = &line[bracket + 1..];
        let Some(close) = rest.find(']') else {
            continue;
        };
        let Ok(idx) = rest[..close].trim().parse::<u32>() else {
            continue;
        };
        let name = rest[close + 1..].trim().to_string();
        if !name.is_empty() {
            devices.push((idx, name));
        }
    }
    devices
}

/// Lists AVFoundation audio devices. Any device can serve as mic or desktop
/// source (e.g. BlackHole routes system audio into an input device).
pub fn list_devices(ffmpeg_path: &str) -> Vec<AudioDevice> {
    let devices = avfoundation_audio_devices(ffmpeg_path);
    let mut out = vec![
        AudioDevice {
            id: "default".to_string(),
            name: "Micrófono / entrada predeterminada".to_string(),
            is_monitor: false,
            is_default: true,
        },
        AudioDevice {
            id: "default".to_string(),
            name: "Dispositivo de audio predeterminado (p.ej. BlackHole para sonido del sistema)"
                .to_string(),
            is_monitor: true,
            is_default: true,
        },
    ];
    for (idx, name) in devices {
        // Any AVFoundation audio device can act as mic or as desktop source
        // (e.g. BlackHole), so each device is offered in both channels.
        out.push(AudioDevice {
            id: idx.to_string(),
            name: name.clone(),
            is_monitor: false,
            is_default: false,
        });
        out.push(AudioDevice {
            id: idx.to_string(),
            name,
            is_monitor: true,
            is_default: false,
        });
    }
    out
}

pub fn resolve_desktop_device(configured: &str, ffmpeg_path: &str) -> Option<String> {
    let trimmed = configured.trim();
    if trimmed.is_empty() || trimmed == "default" {
        // macOS cannot capture system output directly; route through a virtual
        // device. Prefer BlackHole when present, otherwise the first device.
        if let Some((idx, _)) = avfoundation_audio_devices(ffmpeg_path)
            .into_iter()
            .find(|(_, name)| name.to_lowercase().contains("blackhole"))
        {
            return Some(idx.to_string());
        }
        return Some("default".to_string());
    }
    Some(trimmed.to_string())
}

pub fn resolve_mic_device(configured: &str, _ffmpeg_path: &str) -> Option<String> {
    let trimmed = configured.trim();
    if trimmed.is_empty() || trimmed == "default" {
        Some("default".to_string())
    } else {
        Some(trimmed.to_string())
    }
}

/// FFmpeg input args for an AVFoundation audio device index (or "default").
pub fn input_args(device: &str, ffmpeg_path: &str) -> Vec<String> {
    let trimmed = device.trim();
    let idx = if trimmed.is_empty() || trimmed == "default" {
        avfoundation_audio_devices(ffmpeg_path)
            .first()
            .map(|(i, _)| i.to_string())
            .unwrap_or_else(|| "default".to_string())
    } else {
        trimmed.to_string()
    };
    vec![
        "-thread_queue_size".into(),
        "1024".into(),
        "-f".into(),
        "avfoundation".into(),
        "-i".into(),
        format!(":{idx}"),
    ]
}

pub async fn run_meter(
    device: String,
    monitor_out: bool,
    levels: Arc<RwLock<AudioLevelsSnapshot>>,
    is_desktop: bool,
    cancelled: Arc<AtomicBool>,
    ffmpeg_path: String,
) {
    let _ = monitor_out; // Local monitoring playback is not supported on macOS yet.

    while !cancelled.load(Ordering::Acquire) {
        let mut cmd = Command::new(&ffmpeg_path);
        cmd.args(["-hide_banner", "-loglevel", "error"]);
        cmd.args(input_args(&device, &ffmpeg_path));
        cmd.args([
            "-f",
            "s16le",
            "-ar",
            "24000",
            "-ac",
            "2",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

        let Ok(mut child) = cmd.spawn() else {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        };
        let Some(mut stdout) = child.stdout.take() else {
            break;
        };

        let mut buf = vec![0u8; 3840];
        let mut smooth_l = -60.0f32;
        let mut smooth_r = -60.0f32;
        let mut last_packet = std::time::Instant::now();

        loop {
            if cancelled.load(Ordering::Acquire) {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return;
            }
            let read_fut = stdout.read(&mut buf);
            match tokio::time::timeout(Duration::from_millis(80), read_fut).await {
                Ok(Ok(0)) | Ok(Err(_)) => break,
                Ok(Ok(n)) => {
                    last_packet = std::time::Instant::now();
                    let (pk_l, pk_r) = super::compute_stereo_peak_db(&buf[..n]);
                    smooth_l = if pk_l > smooth_l {
                        pk_l
                    } else {
                        (smooth_l - 2.5).max(pk_l).max(-60.0)
                    };
                    smooth_r = if pk_r > smooth_r {
                        pk_r
                    } else {
                        (smooth_r - 2.5).max(pk_r).max(-60.0)
                    };
                    update_levels(&levels, is_desktop, smooth_l, smooth_r);
                }
                Err(_) => {
                    if last_packet.elapsed() >= Duration::from_millis(80) {
                        smooth_l = (smooth_l - 3.5).max(-60.0);
                        smooth_r = (smooth_r - 3.5).max(-60.0);
                        update_levels(&levels, is_desktop, smooth_l, smooth_r);
                    }
                }
            }
        }
        let _ = child.wait().await;
        if !cancelled.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}
