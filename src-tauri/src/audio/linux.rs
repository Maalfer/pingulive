use super::{update_levels, AudioDevice, AudioLevelsSnapshot};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// Lists available PulseAudio / PipeWire audio input and monitor devices.
pub fn list_devices(_ffmpeg_path: &str) -> Vec<AudioDevice> {
    let default_sink = pactl_single("get-default-sink");
    let default_source = pactl_single("get-default-source");

    let mut devices = Vec::new();
    let Ok(output) = std::process::Command::new("pactl")
        .args(["list", "sources"])
        .output()
    else {
        return fallback_devices();
    };
    if !output.status.success() {
        return fallback_devices();
    }

    let mut parsed = parse_pactl_sources(&String::from_utf8_lossy(&output.stdout));

    // Also inspect sinks in case a sink's monitor wasn't emitted directly.
    if let Ok(sinks_out) = std::process::Command::new("pactl")
        .args(["list", "sinks"])
        .output()
    {
        if sinks_out.status.success() {
            let sinks = parse_pactl_sinks(&String::from_utf8_lossy(&sinks_out.stdout));
            for (sink_id, sink_desc) in sinks {
                let mon_id = format!("{sink_id}.monitor");
                if !parsed.iter().any(|d| d.id == mon_id) {
                    parsed.push(AudioDevice {
                        id: mon_id,
                        name: format!("Monitor of {sink_desc}"),
                        is_monitor: true,
                        is_default: false,
                    });
                }
            }
        }
    }

    let default_mon_id = default_sink.as_deref().map(|s| format!("{s}.monitor"));
    for d in &mut parsed {
        if d.is_monitor && default_mon_id.as_deref() == Some(d.id.as_str()) {
            d.is_default = true;
        } else if !d.is_monitor && default_source.as_deref() == Some(d.id.as_str()) {
            d.is_default = true;
        }
    }

    let default_desktop_label = parsed
        .iter()
        .find(|d| d.is_monitor && d.is_default)
        .map(|d| format!("Predeterminado ({})", d.name))
        .unwrap_or_else(|| "Audio del sistema predeterminado".to_string());

    let default_mic_label = parsed
        .iter()
        .find(|d| !d.is_monitor && d.is_default)
        .map(|d| format!("Predeterminado ({})", d.name))
        .unwrap_or_else(|| "Micrófono predeterminado".to_string());

    devices.push(AudioDevice {
        id: "default".to_string(),
        name: default_desktop_label,
        is_monitor: true,
        is_default: true,
    });
    devices.push(AudioDevice {
        id: "default".to_string(),
        name: default_mic_label,
        is_monitor: false,
        is_default: true,
    });

    devices.extend(parsed);
    devices
}

fn fallback_devices() -> Vec<AudioDevice> {
    vec![
        AudioDevice {
            id: "default".to_string(),
            name: "Audio del sistema predeterminado".to_string(),
            is_monitor: true,
            is_default: true,
        },
        AudioDevice {
            id: "default".to_string(),
            name: "Micrófono predeterminado".to_string(),
            is_monitor: false,
            is_default: true,
        },
    ]
}

fn pactl_single(subcmd: &str) -> Option<String> {
    let output = std::process::Command::new("pactl")
        .arg(subcmd)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

pub fn default_monitor_device(_ffmpeg_path: &str) -> Option<String> {
    if let Some(sink) = pactl_single("get-default-sink") {
        return Some(format!("{sink}.monitor"));
    }
    list_devices("ffmpeg")
        .into_iter()
        .find(|d| d.is_monitor && d.id != "default")
        .map(|d| d.id)
}

pub fn default_mic_device(_ffmpeg_path: &str) -> Option<String> {
    if let Some(src) = pactl_single("get-default-source") {
        // PipeWire sometimes points default-source to a sink monitor when no mic is attached.
        if !src.ends_with(".monitor") {
            return Some(src);
        }
    }
    list_devices("ffmpeg")
        .into_iter()
        .find(|d| !d.is_monitor && d.id != "default")
        .map(|d| d.id)
}

pub fn resolve_desktop_device(configured: &str, _ffmpeg_path: &str) -> Option<String> {
    let trimmed = configured.trim();
    if trimmed.is_empty() || trimmed == "default" {
        default_monitor_device(_ffmpeg_path)
    } else {
        Some(trimmed.to_string())
    }
}

pub fn resolve_mic_device(configured: &str, _ffmpeg_path: &str) -> Option<String> {
    let trimmed = configured.trim();
    if trimmed.is_empty() || trimmed == "default" {
        default_mic_device(_ffmpeg_path)
    } else {
        Some(trimmed.to_string())
    }
}

/// FFmpeg input args for a PulseAudio source.
pub fn input_args(device: &str, _ffmpeg_path: &str) -> Vec<String> {
    vec![
        "-thread_queue_size".into(),
        "1024".into(),
        "-f".into(),
        "pulse".into(),
        "-i".into(),
        device.to_string(),
    ]
}

fn parse_pactl_sources(output: &str) -> Vec<AudioDevice> {
    let mut devices = Vec::new();
    let mut current_name: Option<String> = None;
    let mut current_desc: Option<String> = None;
    let mut current_monitor_of: Option<String> = None;

    let flush = |devices: &mut Vec<AudioDevice>,
                 name: &mut Option<String>,
                 desc: &mut Option<String>,
                 monitor_of: &mut Option<String>| {
        if let Some(id) = name.take() {
            let is_monitor = id.ends_with(".monitor")
                || monitor_of
                    .as_deref()
                    .is_some_and(|v| !v.eq_ignore_ascii_case("n/a"));
            let label = desc.take().unwrap_or_else(|| id.clone());
            devices.push(AudioDevice {
                id,
                name: label,
                is_monitor,
                is_default: false,
            });
        }
        *desc = None;
        *monitor_of = None;
    };

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.starts_with("Source #") || line.starts_with("Fuente #") {
            flush(
                &mut devices,
                &mut current_name,
                &mut current_desc,
                &mut current_monitor_of,
            );
            continue;
        }
        if let Some(val) = line
            .strip_prefix("Name:")
            .or_else(|| line.strip_prefix("Nombre:"))
        {
            current_name = Some(val.trim().to_string());
        } else if let Some(val) = line
            .strip_prefix("Description:")
            .or_else(|| line.strip_prefix("Descripción:"))
        {
            current_desc = Some(val.trim().to_string());
        } else if let Some(val) = line
            .strip_prefix("Monitor of Sink:")
            .or_else(|| line.strip_prefix("Monitor del destino:"))
        {
            current_monitor_of = Some(val.trim().to_string());
        }
    }
    flush(
        &mut devices,
        &mut current_name,
        &mut current_desc,
        &mut current_monitor_of,
    );
    devices
}

fn parse_pactl_sinks(output: &str) -> Vec<(String, String)> {
    let mut sinks = Vec::new();
    let mut current_name: Option<String> = None;
    let mut current_desc: Option<String> = None;

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.starts_with("Sink #") || line.starts_with("Destino #") {
            if let Some(id) = current_name.take() {
                let desc = current_desc.take().unwrap_or_else(|| id.clone());
                sinks.push((id, desc));
            }
            current_desc = None;
            continue;
        }
        if let Some(val) = line
            .strip_prefix("Name:")
            .or_else(|| line.strip_prefix("Nombre:"))
        {
            current_name = Some(val.trim().to_string());
        } else if let Some(val) = line
            .strip_prefix("Description:")
            .or_else(|| line.strip_prefix("Descripción:"))
        {
            current_desc = Some(val.trim().to_string());
        }
    }
    if let Some(id) = current_name.take() {
        let desc = current_desc.take().unwrap_or_else(|| id.clone());
        sinks.push((id, desc));
    }
    sinks
}

// ============================================================
// Real-Time Audio Meter & Local Monitoring (parec / pacat)
// ============================================================

pub async fn run_meter(
    device: String,
    monitor_out: bool,
    levels: Arc<RwLock<AudioLevelsSnapshot>>,
    is_desktop: bool,
    cancelled: Arc<AtomicBool>,
    _ffmpeg_path: String,
) {
    // 24 kHz stereo s16le = 96 KB/s -> ~3840 bytes every 40ms.
    const CHUNK_BYTES: usize = 3840;

    while !cancelled.load(Ordering::Acquire) {
        let mut cmd = Command::new("parec");
        cmd.args([
            "--format=s16le",
            "--rate=24000",
            "--channels=2",
            "--latency-msec=40",
            "--raw",
            "--device",
            &device,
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

        // Optional local monitoring playback via pacat
        let mut monitor_child = if monitor_out {
            let mut mcmd = Command::new("pacat");
            mcmd.args([
                "--playback",
                "--format=s16le",
                "--rate=24000",
                "--channels=2",
                "--latency-msec=40",
                "--raw",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
            mcmd.spawn().ok()
        } else {
            None
        };
        let mut monitor_stdin = monitor_child.as_mut().and_then(|c| c.stdin.take());

        let mut buf = vec![0u8; CHUNK_BYTES];
        let mut smooth_l = -60.0f32;
        let mut smooth_r = -60.0f32;
        let mut last_packet = Instant::now();

        loop {
            if cancelled.load(Ordering::Acquire) {
                let _ = child.kill().await;
                let _ = child.wait().await;
                if let Some(mut mc) = monitor_child {
                    let _ = mc.kill().await;
                    let _ = mc.wait().await;
                }
                return;
            }

            let read_fut = stdout.read(&mut buf);
            match tokio::time::timeout(Duration::from_millis(80), read_fut).await {
                Ok(Ok(0)) | Ok(Err(_)) => break,
                Ok(Ok(n)) => {
                    last_packet = Instant::now();
                    if let Some(ref mut min) = monitor_stdin {
                        use tokio::io::AsyncWriteExt;
                        if min.write_all(&buf[..n]).await.is_err() {
                            monitor_stdin = None;
                        }
                    }
                    let (pk_l, pk_r) = super::compute_stereo_peak_db(&buf[..n]);
                    // Instant attack, smooth release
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
                    // Decay smoothly to -60 dB when PipeWire pauses corked/silent streams
                    if last_packet.elapsed() >= Duration::from_millis(80) {
                        smooth_l = (smooth_l - 3.5).max(-60.0);
                        smooth_r = (smooth_r - 3.5).max(-60.0);
                        update_levels(&levels, is_desktop, smooth_l, smooth_r);
                    }
                }
            }
        }

        let _ = child.wait().await;
        if let Some(mut mc) = monitor_child {
            let _ = mc.kill().await;
            let _ = mc.wait().await;
        }
        if !cancelled.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pactl_sources_output() {
        let sample = "\
Source #42
\tState: RUNNING
\tName: alsa_output.pci-0000_00_1f.3.analog-stereo.monitor
\tDescription: Monitor of Built-in Audio Analog Stereo
\tMonitor of Sink: alsa_output.pci-0000_00_1f.3.analog-stereo

Source #43
\tState: SUSPENDED
\tName: alsa_input.usb-Blue_Microphones-00.mono-fallback
\tDescription: Blue Yeti Analog Mono
\tMonitor of Sink: n/a
";
        let devices = parse_pactl_sources(sample);
        assert_eq!(devices.len(), 2);
        assert!(devices[0].is_monitor);
        assert_eq!(devices[0].name, "Monitor of Built-in Audio Analog Stereo");
        assert!(!devices[1].is_monitor);
        assert_eq!(devices[1].name, "Blue Yeti Analog Mono");
    }
}
