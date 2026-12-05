//! Windows audio: DirectShow devices for mics, WASAPI loopback for desktop audio.

use super::{update_levels, AudioDevice, AudioLevelsSnapshot};
use crate::wasapi_loopback;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// Device id for the WASAPI loopback desktop-audio pseudo device.
pub const LOOPBACK_ID: &str = "wasapi-loopback";

/// Lists DirectShow audio devices plus the WASAPI loopback desktop source.
pub fn list_devices(ffmpeg_path: &str) -> Vec<AudioDevice> {
    let names = dshow_audio_devices(ffmpeg_path);

    let default_name = names.first().cloned();
    let default_label = default_name
        .as_deref()
        .map(|n| format!("Predeterminado ({n})"))
        .unwrap_or_else(|| "Micrófono predeterminado".to_string());

    let mut devices = vec![
        AudioDevice {
            id: LOOPBACK_ID.to_string(),
            name: "Audio del sistema (WASAPI loopback)".to_string(),
            is_monitor: true,
            is_default: true,
        },
        AudioDevice {
            id: "default".to_string(),
            name: default_label,
            is_monitor: false,
            is_default: true,
        },
    ];

    for name in names {
        devices.push(AudioDevice {
            id: name.clone(),
            name,
            is_monitor: false,
            is_default: false,
        });
    }
    devices
}

fn dshow_audio_devices(ffmpeg_path: &str) -> Vec<String> {
    let output = match std::process::Command::new(ffmpeg_path)
        .args(["-hide_banner", "-list_devices", "true", "-i", "dummy"])
        .output()
    {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
        _ => return Vec::new(),
    };
    let mut names = Vec::new();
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
        if let Some(start) = line.find('"') {
            if let Some(end) = line[start + 1..].find('"') {
                names.push(line[start + 1..start + 1 + end].to_string());
            }
        }
    }
    names
}

fn first_mic_device(ffmpeg_path: &str) -> Option<String> {
    dshow_audio_devices(ffmpeg_path).into_iter().next()
}

pub fn resolve_desktop_device(configured: &str, _ffmpeg_path: &str) -> Option<String> {
    let trimmed = configured.trim();
    if trimmed.is_empty() || trimmed == "default" {
        Some(LOOPBACK_ID.to_string())
    } else {
        Some(trimmed.to_string())
    }
}

pub fn resolve_mic_device(configured: &str, ffmpeg_path: &str) -> Option<String> {
    let trimmed = configured.trim();
    if trimmed.is_empty() || trimmed == "default" {
        first_mic_device(ffmpeg_path)
    } else if trimmed == LOOPBACK_ID {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// FFmpeg input args for a DirectShow audio device or the WASAPI loopback TCP source.
pub fn input_args(device: &str, ffmpeg_path: &str) -> Vec<String> {
    if device == LOOPBACK_ID {
        if let Ok((port, format)) = wasapi_loopback::ensure_server() {
            return vec![
                "-thread_queue_size".into(),
                "1024".into(),
                "-f".into(),
                "s16le".into(),
                "-ar".into(),
                format.sample_rate.to_string(),
                "-ac".into(),
                format.channels.to_string(),
                "-i".into(),
                format!("tcp://127.0.0.1:{port}"),
            ];
        }
        tracing::warn!("WASAPI loopback no disponible; se usa silencio para el audio de escritorio");
        return vec![
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            "anullsrc=channel_layout=stereo:sample_rate=48000".into(),
        ];
    }
    let _ = ffmpeg_path;
    vec![
        "-thread_queue_size".into(),
        "1024".into(),
        "-f".into(),
        "dshow".into(),
        "-i".into(),
        format!("audio=\"{device}\""),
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
    let _ = monitor_out; // Local monitoring playback is not supported on Windows yet.

    if device == LOOPBACK_ID {
        let cancel = Arc::clone(&cancelled);
        let levels_clone = Arc::clone(&levels);
        tokio::task::spawn_blocking(move || {
            let mut smooth_l = -60.0f32;
            let mut smooth_r = -60.0f32;
            let mut last_packet = std::time::Instant::now();
            let _ = wasapi_loopback::capture_with_handler(&mut |pcm| {
                if cancel.load(Ordering::Acquire) {
                    return false;
                }
                last_packet = std::time::Instant::now();
                let (pk_l, pk_r) = super::compute_stereo_peak_db(pcm);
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
                update_levels(&levels_clone, is_desktop, smooth_l, smooth_r);
                true
            });
        });
        // Keep the task alive marker; the blocking thread exits on cancel.
        while !cancelled.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        return;
    }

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

