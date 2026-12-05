use crate::compositor::Compositor;
use crate::config::{AppConfig, RecordingFormat};
use crate::ffmpeg_proc::{
    configure_pipeline, spawn_managed_ffmpeg, PipelinePurpose, ProcessController,
};
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::path::Path;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::Mutex;

#[derive(Default)]
struct RecordingInner {
    controller: Option<ProcessController>,
    started_at: Option<DateTime<Utc>>,
    output_path: Option<String>,
    last_error: Option<String>,
}

#[derive(Clone, Default)]
pub struct RecordingManager {
    inner: Arc<Mutex<RecordingInner>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecordingSnapshot {
    pub running: bool,
    pub started_at: Option<String>,
    pub output_path: Option<String>,
    pub last_error: Option<String>,
}

impl RecordingManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn start(
        &self,
        config: &AppConfig,
        output_dir: &Path,
        compositor: Option<Compositor>,
    ) -> Result<RecordingSnapshot> {
        {
            let inner = self.inner.lock().await;
            if inner.controller.is_some() {
                return Err(anyhow!("Ya hay una grabación en curso"));
            }
        }

        tokio::fs::create_dir_all(output_dir)
            .await
            .with_context(|| {
                format!(
                    "No se pudo crear la carpeta de grabaciones: {}",
                    output_dir.display()
                )
            })?;

        let ext = config.encoding.recording_format.extension();
        let timestamp = Utc::now().format("%Y%m%d-%H%M%S");
        let output_path = output_dir.join(format!("pingulive-{timestamp}.{ext}"));

        let (cmd, needs_stdin) = build_recording_command(config, &output_path).await?;
        let canvas_size = config.encoding.parsed_resolution();
        let fps = config.encoding.clamped_fps();

        if let Some(ref comp) = compositor {
            comp.set_recording_active(true);
        }

        let inner_for_exit = Arc::clone(&self.inner);
        let comp_for_exit = compositor.clone();

        let controller = match spawn_managed_ffmpeg(
            cmd,
            needs_stdin,
            compositor.clone(),
            canvas_size,
            fps,
            |_| {},
            move |exit_err| {
                if let Some(comp) = comp_for_exit {
                    comp.set_recording_active(false);
                }
                tokio::spawn(async move {
                    let mut guard = inner_for_exit.lock().await;
                    guard.controller = None;
                    if let Some(err) = exit_err {
                        guard.last_error = Some(err);
                    }
                });
            },
        ) {
            Ok(ctrl) => ctrl,
            Err(e) => {
                if let Some(comp) = compositor {
                    comp.set_recording_active(false);
                }
                return Err(e);
            }
        };

        let mut inner = self.inner.lock().await;
        inner.controller = Some(controller);
        inner.started_at = Some(Utc::now());
        inner.output_path = Some(output_path.display().to_string());
        inner.last_error = None;
        Ok(Self::snapshot_inner(&inner))
    }

    pub async fn stop(&self, compositor: Option<Compositor>) -> Result<RecordingSnapshot> {
        let ctrl = {
            let mut inner = self.inner.lock().await;
            inner.controller.take()
        };

        if let Some(ctrl) = ctrl {
            ctrl.stop().await;
            if let Some(comp) = compositor {
                comp.set_recording_active(false);
            }
        }
        Ok(self.snapshot().await)
    }

    pub async fn snapshot(&self) -> RecordingSnapshot {
        let inner = self.inner.lock().await;
        Self::snapshot_inner(&inner)
    }

    fn snapshot_inner(inner: &RecordingInner) -> RecordingSnapshot {
        RecordingSnapshot {
            running: inner.controller.is_some(),
            started_at: inner.started_at.map(|t| t.to_rfc3339()),
            output_path: inner.output_path.clone(),
            last_error: inner.last_error.clone(),
        }
    }
}

pub async fn build_recording_command(
    config: &AppConfig,
    output_path: &Path,
) -> Result<(Command, bool)> {
    let mut cmd = Command::new(&config.encoding.ffmpeg_path);
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    let needs_stdin = configure_pipeline(
        &mut cmd,
        config,
        config.encoding.recording_encoder,
        PipelinePurpose::Recording,
    )
    .await?;

    match config.encoding.recording_format {
        RecordingFormat::Mp4 => {
            cmd.args([
                "-movflags",
                "+frag_keyframe+empty_moov+default_base_moof",
                "-f",
                "mp4",
            ])
            .arg(output_path);
        }
        RecordingFormat::Mkv => {
            cmd.args(["-f", "matroska"]).arg(output_path);
        }
    }

    Ok((cmd, needs_stdin))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppConfig, RecordingEncoder};

    #[tokio::test]
    async fn cpu_recording_uses_constant_quality_and_respects_bitrate_ceiling() {
        let mut config = AppConfig::default();
        config.input.kind = "test".to_string();
        config.encoding.recording_video_bitrate = "14000k".to_string();
        let output = std::env::temp_dir().join("pingulive-quality-test.mp4");

        let (cmd, _) = build_recording_command(&config, &output).await.unwrap();
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let quality_index = args.iter().position(|arg| arg == "-crf").unwrap();
        let maxrate_index = args.iter().position(|arg| arg == "-maxrate").unwrap();

        assert_eq!(args[quality_index + 1], "10");
        assert_eq!(args[maxrate_index + 1], "14000k");
        assert!(!args.iter().any(|arg| arg == "-b:v"));
        assert!(!args.iter().any(|arg| arg == "zerolatency"));
    }

    #[tokio::test]
    async fn scene_recording_uses_full_hd_raw_frame_size_by_default() {
        let mut config = AppConfig::default();
        config.input.kind = "scene".to_string();
        let output = std::env::temp_dir().join("pingulive-resolution-test.mp4");

        let (cmd, needs_stdin) = build_recording_command(&config, &output).await.unwrap();
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let size_index = args.iter().position(|arg| arg == "-s").unwrap();
        let input_index = args.iter().position(|arg| arg == "-i").unwrap();

        assert!(needs_stdin);
        assert_eq!(args[size_index + 1], "1920x1080");
        assert_eq!(args[input_index + 1], "pipe:0");
        assert!(!args[..input_index]
            .iter()
            .any(|arg| arg == "-thread_queue_size"));
    }

    #[tokio::test]
    #[ignore = "requires ffmpeg in PATH"]
    async fn recording_creates_mp4_and_finalizes_when_stopped() {
        let mut config = AppConfig::default();
        config.input.kind = "test".to_string();
        config.encoding.resolution = "320x240".to_string();
        config.encoding.fps = 10;
        config.encoding.video_bitrate = "300k".to_string();
        config.encoding.audio_bitrate = "64k".to_string();
        config.encoding.preset = "ultrafast".to_string();

        let output_dir = std::env::temp_dir().join(format!(
            "pingulive-recording-test-{}",
            Utc::now().timestamp_millis()
        ));
        let manager = RecordingManager::new();
        let started = manager.start(&config, &output_dir, None).await.unwrap();
        assert!(started.running);
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;

        let stopped = manager.stop(None).await.unwrap();
        assert!(!stopped.running);
        let path = stopped.output_path.unwrap();
        let metadata = tokio::fs::metadata(&path).await.unwrap();
        assert!(metadata.len() > 0);
        tokio::fs::remove_dir_all(output_dir).await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires a working VAAPI or NVENC encoder"]
    async fn gpu_recording_creates_mp4_and_finalizes_when_stopped() {
        let mut config = AppConfig::default();
        config.input.kind = "test".to_string();
        config.encoding.recording_encoder = RecordingEncoder::Gpu;
        config.encoding.resolution = "320x240".to_string();
        config.encoding.fps = 10;
        config.encoding.video_bitrate = "300k".to_string();
        config.encoding.audio_bitrate = "64k".to_string();

        let output_dir = std::env::temp_dir().join(format!(
            "pingulive-gpu-recording-test-{}",
            Utc::now().timestamp_millis()
        ));
        let manager = RecordingManager::new();
        let started = manager.start(&config, &output_dir, None).await.unwrap();
        assert!(started.running);
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;

        let stopped = manager.stop(None).await.unwrap();
        assert!(!stopped.running);
        assert_eq!(stopped.last_error, None);
        let path = stopped.output_path.unwrap();
        let metadata = tokio::fs::metadata(&path).await.unwrap();
        assert!(metadata.len() > 0);
        tokio::fs::remove_dir_all(output_dir).await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires ffmpeg in PATH"]
    async fn scene_compositor_records_mp4_via_rawvideo_pipe() {
        let mut config = AppConfig::default();
        config.input.kind = "scene".to_string();
        config.encoding.resolution = "320x240".to_string();
        config.encoding.fps = 10;
        config.encoding.video_bitrate = "400k".to_string();
        config.encoding.audio_bitrate = "64k".to_string();
        config.encoding.preset = "ultrafast".to_string();
        config.scenes[0].sources = vec![crate::config::Source {
            id: "bars-1".to_string(),
            name: "Barras".to_string(),
            kind: "color".to_string(),
            enabled: true,
            transform: crate::config::SourceTransform::default(),
            settings: crate::config::SourceSettings {
                color: Some("test".to_string()),
                ..Default::default()
            },
        }];

        let comp = Compositor::new(&config, ":0".to_string());
        comp.sync_config(&config).await;
        let comp_task = {
            let comp_loop = comp.clone();
            tokio::spawn(async move {
                comp_loop.run_loop().await;
            })
        };

        let output_dir = std::env::temp_dir().join(format!(
            "pingulive-scene-recording-test-{}",
            Utc::now().timestamp_millis()
        ));
        let manager = RecordingManager::new();
        let started = manager
            .start(&config, &output_dir, Some(comp.clone()))
            .await
            .unwrap();
        assert!(started.running);
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;

        let stopped = manager.stop(Some(comp)).await.unwrap();
        comp_task.abort();
        assert!(!stopped.running);
        assert_eq!(stopped.last_error, None);
        let path = stopped.output_path.unwrap();
        let metadata = tokio::fs::metadata(&path).await.unwrap();
        assert!(metadata.len() > 0);
        tokio::fs::remove_dir_all(output_dir).await.unwrap();
    }
}
