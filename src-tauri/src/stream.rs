use crate::compositor::Compositor;
use crate::config::{AppConfig, PlatformConfig};
use crate::ffmpeg_proc::{
    configure_pipeline, spawn_managed_ffmpeg, PipelinePurpose, ProcessController,
};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::Mutex;

#[derive(Debug, Clone, Serialize)]
pub struct PlatformStatus {
    pub key: String,
    pub name: String,
    pub enabled: bool,
    pub ready: bool,
    pub masked_key: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct StreamSnapshot {
    pub running: bool,
    pub started_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub last_log: Option<String>,
    pub outputs: Vec<String>,
    pub pid: Option<u32>,
}

#[derive(Default)]
struct StreamInner {
    controller: Option<ProcessController>,
    started_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
    last_log: Option<String>,
    outputs: Vec<String>,
}

#[derive(Clone, Default)]
pub struct StreamManager {
    inner: Arc<Mutex<StreamInner>>,
}

impl StreamManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn start(
        &self,
        config: &AppConfig,
        compositor: Option<Compositor>,
    ) -> Result<StreamSnapshot> {
        {
            let inner = self.inner.lock().await;
            if inner.controller.is_some() {
                return Err(anyhow!("El stream ya está en ejecución"));
            }
        }

        let targets: Vec<PlatformConfig> =
            config.enabled_platforms().into_iter().cloned().collect();

        if targets.is_empty() {
            return Err(anyhow!(
                "No hay plataformas habilitadas con URL y stream key. Configúralas en Ajustes."
            ));
        }

        let (cmd, needs_stdin) = build_stream_command(config, &targets).await?;
        let outputs = targets.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        let canvas_size = config.encoding.parsed_resolution();
        let fps = config.encoding.clamped_fps();

        if let Some(ref comp) = compositor {
            comp.set_stream_active(true);
        }

        let inner_for_log = Arc::clone(&self.inner);
        let inner_for_exit = Arc::clone(&self.inner);
        let comp_for_exit = compositor.clone();
        let outputs_for_exit = outputs.clone();

        let controller = match spawn_managed_ffmpeg(
            cmd,
            needs_stdin,
            compositor.clone(),
            canvas_size,
            fps,
            move |line| {
                let inner = Arc::clone(&inner_for_log);
                tokio::spawn(async move {
                    let mut guard = inner.lock().await;
                    guard.last_log = Some(line);
                });
            },
            move |exit_err| {
                if let Some(comp) = comp_for_exit {
                    comp.set_stream_active(false);
                }
                tokio::spawn(async move {
                    let mut guard = inner_for_exit.lock().await;
                    guard.controller = None;
                    if let Some(err) = exit_err {
                        guard.last_error =
                            Some(format!("{err} (salidas: {}).", outputs_for_exit.join(", ")));
                    }
                });
            },
        ) {
            Ok(ctrl) => ctrl,
            Err(e) => {
                if let Some(comp) = compositor {
                    comp.set_stream_active(false);
                }
                return Err(e);
            }
        };

        let pid = controller.pid;
        let mut inner = self.inner.lock().await;
        inner.controller = Some(controller);
        inner.started_at = Some(Utc::now());
        inner.last_error = None;
        inner.last_log = Some("Iniciando ffmpeg...".to_string());
        inner.outputs = outputs.clone();

        Ok(StreamSnapshot {
            running: true,
            started_at: inner.started_at,
            last_error: None,
            last_log: inner.last_log.clone(),
            outputs,
            pid,
        })
    }

    pub async fn stop(&self, compositor: Option<Compositor>) -> Result<StreamSnapshot> {
        let ctrl = {
            let mut inner = self.inner.lock().await;
            inner.controller.take()
        };

        if let Some(ctrl) = ctrl {
            ctrl.stop().await;
            if let Some(comp) = compositor {
                comp.set_stream_active(false);
            }
            let mut inner = self.inner.lock().await;
            inner.last_log = Some("Stream detenido por el usuario.".to_string());
            inner.last_error = None;
        } else {
            let mut inner = self.inner.lock().await;
            inner.last_log = Some("No había stream en ejecución.".to_string());
        }

        Ok(self.snapshot().await)
    }

    pub async fn snapshot(&self) -> StreamSnapshot {
        let inner = self.inner.lock().await;
        StreamSnapshot {
            running: inner.controller.is_some(),
            started_at: inner.started_at,
            last_error: inner.last_error.clone(),
            last_log: inner.last_log.clone(),
            outputs: inner.outputs.clone(),
            pid: inner.controller.as_ref().and_then(|c| c.pid),
        }
    }
}

pub async fn build_stream_command(
    config: &AppConfig,
    targets: &[PlatformConfig],
) -> Result<(Command, bool)> {
    let mut cmd = Command::new(&config.encoding.ffmpeg_path);
    cmd.args(["-hide_banner", "-loglevel", "warning"]);
    let needs_stdin = configure_pipeline(
        &mut cmd,
        config,
        config.encoding.stream_encoder,
        PipelinePurpose::Stream,
    )
    .await?;

    if targets.len() == 1 {
        let url = targets[0].full_rtmp_url();
        cmd.args(["-f", "flv", &url]);
    } else {
        let tee = targets
            .iter()
            .map(|t| format!("[f=flv:onfail=ignore]{}", t.full_rtmp_url()))
            .collect::<Vec<_>>()
            .join("|");
        cmd.args([
            "-use_fifo",
            "1",
            "-fifo_options",
            "attempt_recovery=1:drop_pkts_on_overflow=1",
            "-f",
            "tee",
            &tee,
        ]);
    }

    Ok((cmd, needs_stdin))
}

pub fn platform_statuses(config: &AppConfig) -> Vec<PlatformStatus> {
    vec![
        PlatformStatus {
            key: "twitch".to_string(),
            name: config.twitch.name.clone(),
            enabled: config.twitch.enabled,
            ready: config.twitch.is_ready(),
            masked_key: config.twitch.masked_key(),
        },
        PlatformStatus {
            key: "youtube".to_string(),
            name: config.youtube.name.clone(),
            enabled: config.youtube.enabled,
            ready: config.youtube.is_ready(),
            masked_key: config.youtube.masked_key(),
        },
        PlatformStatus {
            key: "twitter".to_string(),
            name: config.twitter.name.clone(),
            enabled: config.twitter.enabled,
            ready: config.twitter.is_ready(),
            masked_key: config.twitter.masked_key(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg_proc::redact_line;

    #[test]
    fn redacts_rtmp_stream_keys_from_logs() {
        let raw = "rtmps://ca.pscp.tv:443/x/secret_key_123 failed";
        assert_eq!(redact_line(raw), "rtmps://ca.pscp.tv:443/x/**** failed");
    }

    #[tokio::test]
    async fn builds_tee_command_for_multiple_platforms() {
        let mut cfg = AppConfig::default();
        cfg.input.kind = "test".to_string();
        cfg.twitch.enabled = true;
        cfg.twitch.stream_key = "tw_123".to_string();
        cfg.youtube.enabled = true;
        cfg.youtube.stream_key = "yt_456".to_string();
        let targets = cfg
            .enabled_platforms()
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        let (cmd, needs_stdin) = build_stream_command(&cfg, &targets).await.unwrap();
        assert!(!needs_stdin);
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(args.contains(&"tee".to_string()));
        assert!(args.contains(&"-use_fifo".to_string()));
    }
}
