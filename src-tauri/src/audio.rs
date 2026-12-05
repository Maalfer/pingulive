use crate::config::AudioConfig;
use serde::Serialize;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_monitor: bool,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ChannelLevels {
    pub left_db: f32,
    pub right_db: f32,
    pub active: bool,
    pub resolved_device: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct AudioLevelsSnapshot {
    pub desktop: ChannelLevels,
    pub mic: ChannelLevels,
}

/// Lists available PulseAudio / PipeWire audio input and monitor devices.
pub fn list_audio_devices() -> Vec<AudioDevice> {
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

pub fn default_monitor_source() -> Option<String> {
    if let Some(sink) = pactl_single("get-default-sink") {
        return Some(format!("{sink}.monitor"));
    }
    // Fallback to first available monitor source
    list_audio_devices()
        .into_iter()
        .find(|d| d.is_monitor && d.id != "default")
        .map(|d| d.id)
}

pub fn default_mic_source() -> Option<String> {
    if let Some(src) = pactl_single("get-default-source") {
        // PipeWire sometimes points default-source to a sink monitor when no mic is attached.
        if !src.ends_with(".monitor") {
            return Some(src);
        }
    }
    list_audio_devices()
        .into_iter()
        .find(|d| !d.is_monitor && d.id != "default")
        .map(|d| d.id)
}

pub fn resolve_desktop_device(configured: &str) -> Option<String> {
    let trimmed = configured.trim();
    if trimmed.is_empty() || trimmed == "default" {
        default_monitor_source()
    } else {
        Some(trimmed.to_string())
    }
}

pub fn resolve_mic_device(configured: &str) -> Option<String> {
    let trimmed = configured.trim();
    if trimmed.is_empty() || trimmed == "default" {
        default_mic_source()
    } else {
        Some(trimmed.to_string())
    }
}

pub fn parse_pactl_sources(output: &str) -> Vec<AudioDevice> {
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

/// Appends PulseAudio / silent audio inputs to `cmd` starting at FFmpeg input index `base_index`.
pub fn configure_scene_audio_inputs(
    cmd: &mut Command,
    audio: &AudioConfig,
    base_index: usize,
) -> Vec<String> {
    let mut channels: Vec<(String, f32)> = Vec::new();

    if audio.desktop.enabled && !audio.desktop.muted && audio.desktop.volume > 0.001 {
        if let Some(device) = resolve_desktop_device(&audio.desktop.device) {
            channels.push((device, audio.desktop.volume.clamp(0.0, 2.0)));
        }
    }

    if audio.mic.enabled && !audio.mic.muted && audio.mic.volume > 0.001 {
        if let Some(device) = resolve_mic_device(&audio.mic.device) {
            channels.push((device, audio.mic.volume.clamp(0.0, 2.0)));
        }
    }

    build_audio_args_for_channels(cmd, &channels, base_index)
}

pub fn build_audio_args_for_channels(
    cmd: &mut Command,
    channels: &[(String, f32)],
    base_index: usize,
) -> Vec<String> {
    if channels.is_empty() {
        cmd.args([
            "-f",
            "lavfi",
            "-i",
            "anullsrc=channel_layout=stereo:sample_rate=48000",
        ]);
        return vec![
            "-map".to_string(),
            "0:v".to_string(),
            "-map".to_string(),
            format!("{base_index}:a"),
        ];
    }

    if channels.len() == 1 {
        let (dev, vol) = &channels[0];
        cmd.args(["-thread_queue_size", "1024", "-f", "pulse", "-i", dev]);
        let mut args = vec![
            "-map".to_string(),
            "0:v".to_string(),
            "-map".to_string(),
            format!("{base_index}:a"),
        ];
        if (*vol - 1.0).abs() > 0.01 {
            args.push("-af".to_string());
            args.push(format!("volume={vol:.3}"));
        }
        return args;
    }

    let mut filter_parts = Vec::new();
    let mut mix_inputs = String::new();
    for (i, (dev, vol)) in channels.iter().enumerate() {
        cmd.args(["-thread_queue_size", "1024", "-f", "pulse", "-i", dev]);
        let input_idx = base_index + i;
        let label = format!("a{i}");
        filter_parts.push(format!("[{input_idx}:a]volume={vol:.3}[{label}]"));
        mix_inputs.push_str(&format!("[{label}]"));
    }
    let filter_complex = format!(
        "{};{}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0[aout]",
        filter_parts.join(";"),
        mix_inputs,
        channels.len()
    );
    vec![
        "-filter_complex".to_string(),
        filter_complex,
        "-map".to_string(),
        "0:v".to_string(),
        "-map".to_string(),
        "[aout]".to_string(),
    ]
}

// ============================================================
// Real-Time Audio Meter & Local Monitoring (parec / pacat)
// ============================================================

struct MeterWorker {
    signature: (String, bool), // (resolved_device, monitoring)
    cancelled: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

#[derive(Clone)]
pub struct AudioMeterManager {
    levels: Arc<RwLock<AudioLevelsSnapshot>>,
    workers: Arc<Mutex<MeterWorkers>>,
}

#[derive(Default)]
struct MeterWorkers {
    desktop: Option<MeterWorker>,
    mic: Option<MeterWorker>,
}

impl Default for AudioMeterManager {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioMeterManager {
    pub fn new() -> Self {
        Self {
            levels: Arc::new(RwLock::new(AudioLevelsSnapshot {
                desktop: ChannelLevels {
                    left_db: -60.0,
                    right_db: -60.0,
                    active: false,
                    resolved_device: None,
                },
                mic: ChannelLevels {
                    left_db: -60.0,
                    right_db: -60.0,
                    active: false,
                    resolved_device: None,
                },
            })),
            workers: Arc::new(Mutex::new(MeterWorkers::default())),
        }
    }

    pub fn snapshot(&self) -> AudioLevelsSnapshot {
        self.levels
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub async fn sync(&self, config: &AudioConfig) {
        let desktop_target = if config.desktop.enabled {
            resolve_desktop_device(&config.desktop.device)
        } else {
            None
        };
        let mic_target = if config.mic.enabled {
            resolve_mic_device(&config.mic.device)
        } else {
            None
        };

        let mut workers = self.workers.lock().await;

        Self::sync_channel(
            &mut workers.desktop,
            desktop_target,
            config.desktop.monitoring,
            Arc::clone(&self.levels),
            true,
        )
        .await;

        Self::sync_channel(
            &mut workers.mic,
            mic_target,
            config.mic.monitoring,
            Arc::clone(&self.levels),
            false,
        )
        .await;
    }

    async fn sync_channel(
        slot: &mut Option<MeterWorker>,
        resolved_device: Option<String>,
        monitoring: bool,
        levels: Arc<RwLock<AudioLevelsSnapshot>>,
        is_desktop: bool,
    ) {
        let desired_sig = resolved_device.clone().map(|dev| (dev, monitoring));

        let same = match (slot.as_ref(), desired_sig.as_ref()) {
            (Some(w), Some(sig)) => &w.signature == sig,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }

        if let Some(old) = slot.take() {
            old.cancelled.store(true, Ordering::Release);
            old.handle.abort();
            let _ = old.handle.await;
        }

        let Some((device, monitor_out)) = desired_sig else {
            if let Ok(mut g) = levels.write() {
                let target = if is_desktop { &mut g.desktop } else { &mut g.mic };
                *target = ChannelLevels {
                    left_db: -60.0,
                    right_db: -60.0,
                    active: false,
                    resolved_device: None,
                };
            }
            return;
        };

        if let Ok(mut g) = levels.write() {
            let target = if is_desktop { &mut g.desktop } else { &mut g.mic };
            target.active = true;
            target.resolved_device = Some(device.clone());
        }

        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel_clone = Arc::clone(&cancelled);
        let dev_clone = device.clone();
        let handle = tokio::spawn(async move {
            run_parec_meter(dev_clone, monitor_out, levels, is_desktop, cancel_clone).await;
        });

        *slot = Some(MeterWorker {
            signature: (device, monitor_out),
            cancelled,
            handle,
        });
    }
}

async fn run_parec_meter(
    device: String,
    monitor_out: bool,
    levels: Arc<RwLock<AudioLevelsSnapshot>>,
    is_desktop: bool,
    cancelled: Arc<AtomicBool>,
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
                    let (pk_l, pk_r) = compute_stereo_peak_db(&buf[..n]);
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

fn update_levels(
    levels: &Arc<RwLock<AudioLevelsSnapshot>>,
    is_desktop: bool,
    left_db: f32,
    right_db: f32,
) {
    if let Ok(mut g) = levels.write() {
        let ch = if is_desktop { &mut g.desktop } else { &mut g.mic };
        ch.left_db = left_db;
        ch.right_db = right_db;
        ch.active = true;
    }
}

pub fn compute_stereo_peak_db(s16_bytes: &[u8]) -> (f32, f32) {
    let mut max_l: i32 = 0;
    let mut max_r: i32 = 0;
    for frame in s16_bytes.chunks_exact(4) {
        let l = i16::from_le_bytes([frame[0], frame[1]]) as i32;
        let r = i16::from_le_bytes([frame[2], frame[3]]) as i32;
        max_l = max_l.max(l.abs());
        max_r = max_r.max(r.abs());
    }
    (sample_to_db(max_l), sample_to_db(max_r))
}

fn sample_to_db(abs_peak: i32) -> f32 {
    if abs_peak <= 0 {
        return -60.0;
    }
    let norm = (abs_peak as f32 / 32768.0).clamp(1e-4, 1.0);
    (20.0 * norm.log10()).clamp(-60.0, 0.0)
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

    #[test]
    fn computes_stereo_peak_db_accurately() {
        // Silence -> -60 dB
        assert_eq!(compute_stereo_peak_db(&[0, 0, 0, 0]), (-60.0, -60.0));
        // Full scale left, half scale right
        let half = 16384i16.to_le_bytes();
        let full = 32767i16.to_le_bytes();
        let (l, r) = compute_stereo_peak_db(&[full[0], full[1], half[0], half[1]]);
        assert!(l > -0.1 && l <= 0.0);
        assert!(r > -6.2 && r < -5.8);
    }

    #[test]
    fn builds_audio_args_for_zero_one_and_two_channels() {
        let mut cmd0 = Command::new("ffmpeg");
        let args0 = build_audio_args_for_channels(&mut cmd0, &[], 1);
        assert_eq!(args0, vec!["-map", "0:v", "-map", "1:a"]);

        let mut cmd2 = Command::new("ffmpeg");
        let args2 = build_audio_args_for_channels(
            &mut cmd2,
            &[("sink.monitor".into(), 1.0), ("mic".into(), 0.5)],
            1,
        );
        assert!(args2.contains(&"-filter_complex".to_string()));
        assert!(args2.contains(&"[aout]".to_string()));
    }
}
