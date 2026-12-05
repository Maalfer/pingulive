use crate::config::AudioConfig;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
compile_error!("Pingulive solo soporta Linux, Windows y macOS");

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "windows")]
use windows as platform;
#[cfg(target_os = "macos")]
use macos as platform;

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

/// Lists audio input devices (and monitor/loopback sources) for this OS.
pub fn list_audio_devices(ffmpeg_path: &str) -> Vec<AudioDevice> {
    platform::list_devices(ffmpeg_path)
}

/// Appends platform audio inputs to `cmd` starting at FFmpeg input index `base_index`.
pub fn configure_scene_audio_inputs(
    cmd: &mut Command,
    audio: &AudioConfig,
    base_index: usize,
    ffmpeg_path: &str,
) -> Vec<String> {
    let mut channels: Vec<(String, f32)> = Vec::new();

    if audio.desktop.enabled && !audio.desktop.muted && audio.desktop.volume > 0.001 {
        if let Some(device) = platform::resolve_desktop_device(&audio.desktop.device, ffmpeg_path) {
            channels.push((device, audio.desktop.volume.clamp(0.0, 2.0)));
        }
    }

    if audio.mic.enabled && !audio.mic.muted && audio.mic.volume > 0.001 {
        if let Some(device) = platform::resolve_mic_device(&audio.mic.device, ffmpeg_path) {
            channels.push((device, audio.mic.volume.clamp(0.0, 2.0)));
        }
    }

    build_audio_args_for_channels(cmd, &channels, base_index, ffmpeg_path)
}

pub fn build_audio_args_for_channels(
    cmd: &mut Command,
    channels: &[(String, f32)],
    base_index: usize,
    ffmpeg_path: &str,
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
        cmd.args(platform::input_args(dev, ffmpeg_path));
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
        cmd.args(platform::input_args(dev, ffmpeg_path));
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
// Real-Time Audio Meter
// ============================================================

struct MeterWorker {
    signature: (String, bool, String), // (resolved_device, monitoring, ffmpeg_path)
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

    pub async fn sync(&self, config: &AudioConfig, ffmpeg_path: &str) {
        let desktop_target = if config.desktop.enabled {
            platform::resolve_desktop_device(&config.desktop.device, ffmpeg_path)
        } else {
            None
        };
        let mic_target = if config.mic.enabled {
            platform::resolve_mic_device(&config.mic.device, ffmpeg_path)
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
            ffmpeg_path,
        )
        .await;

        Self::sync_channel(
            &mut workers.mic,
            mic_target,
            config.mic.monitoring,
            Arc::clone(&self.levels),
            false,
            ffmpeg_path,
        )
        .await;
    }

    async fn sync_channel(
        slot: &mut Option<MeterWorker>,
        resolved_device: Option<String>,
        monitoring: bool,
        levels: Arc<RwLock<AudioLevelsSnapshot>>,
        is_desktop: bool,
        ffmpeg_path: &str,
    ) {
        let desired_sig = resolved_device
            .clone()
            .map(|dev| (dev, monitoring, ffmpeg_path.to_string()));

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

        let Some((device, _monitor_out, ffmpeg)) = desired_sig else {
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
        let ffmpeg_clone = ffmpeg.clone();
        let handle = tokio::spawn(async move {
            platform::run_meter(
                dev_clone,
                monitoring,
                levels,
                is_desktop,
                cancel_clone,
                ffmpeg_clone,
            )
            .await;
        });

        *slot = Some(MeterWorker {
            signature: (device, monitoring, ffmpeg),
            cancelled,
            handle,
        });
    }
}

pub fn update_levels(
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
    fn computes_stereo_peak_db_accurately() {
        assert_eq!(compute_stereo_peak_db(&[0, 0, 0, 0]), (-60.0, -60.0));
        let half = 16384i16.to_le_bytes();
        let full = 32767i16.to_le_bytes();
        let (l, r) = compute_stereo_peak_db(&[full[0], full[1], half[0], half[1]]);
        assert!(l > -0.1 && l <= 0.0);
        assert!(r > -6.2 && r < -5.8);
    }

    #[test]
    fn builds_audio_args_for_zero_one_and_two_channels() {
        let mut cmd0 = Command::new("ffmpeg");
        let args0 = build_audio_args_for_channels(&mut cmd0, &[], 1, "ffmpeg");
        assert_eq!(args0, vec!["-map", "0:v", "-map", "1:a"]);

        let mut cmd2 = Command::new("ffmpeg");
        let args2 = build_audio_args_for_channels(
            &mut cmd2,
            &[("sink.monitor".into(), 1.0), ("mic".into(), 0.5)],
            1,
            "ffmpeg",
        );
        assert!(args2.contains(&"-filter_complex".to_string()));
        assert!(args2.contains(&"[aout]".to_string()));
    }
}
