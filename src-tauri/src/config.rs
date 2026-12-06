use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static ID_COUNTER: AtomicU64 = AtomicU64::new(1);

pub fn unique_id(prefix: &str) -> String {
    let seq = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{}-{seq}", now_ms())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitMode {
    Contain,
    Cover,
    Stretch,
}

impl Default for FitMode {
    fn default() -> Self {
        Self::Contain
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceTransform {
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default = "default_one")]
    pub width: f32,
    #[serde(default = "default_one")]
    pub height: f32,
    #[serde(default = "default_one")]
    pub opacity: f32,
    #[serde(default)]
    pub fit_mode: FitMode,
}

fn default_one() -> f32 {
    1.0
}

impl Default for SourceTransform {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            opacity: 1.0,
            fit_mode: FitMode::Contain,
        }
    }
}

impl SourceTransform {
    pub fn clamped(mut self) -> Self {
        self.x = if self.x.is_finite() {
            self.x.clamp(-1.0, 1.5)
        } else {
            0.0
        };
        self.y = if self.y.is_finite() {
            self.y.clamp(-1.0, 1.5)
        } else {
            0.0
        };
        self.width = if self.width.is_finite() {
            self.width.clamp(0.05, 2.0)
        } else {
            1.0
        };
        self.height = if self.height.is_finite() {
            self.height.clamp(0.05, 2.0)
        } else {
            1.0
        };
        self.opacity = if self.opacity.is_finite() {
            self.opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self
    }

    pub fn pip_bottom_right() -> Self {
        Self {
            x: 0.72,
            y: 0.68,
            width: 0.25,
            height: 0.28,
            opacity: 1.0,
            fit_mode: FitMode::Cover,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct SourceSettings {
    #[serde(default)]
    pub display: Option<String>,
    #[serde(default)]
    pub restore_token: Option<String>,
    #[serde(default)]
    pub device: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub font_size: Option<u32>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub bg_color: Option<String>,
    #[serde(default)]
    pub loop_media: Option<bool>,
    #[serde(default)]
    pub url: Option<String>,
    /// When true the source cannot be moved/resized with the gizmo.
    #[serde(default)]
    pub locked: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    pub name: String,
    /// "screen_capture" | "window_capture" | "camera" | "image" | "media" | "text" | "color" | "browser"
    pub kind: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub transform: SourceTransform,
    #[serde(default)]
    pub settings: SourceSettings,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scene {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub sources: Vec<Source>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    Cut,
    Fade,
}

impl Default for TransitionKind {
    fn default() -> Self {
        Self::Fade
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioChannelConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_audio_device")]
    pub device: String,
    #[serde(default = "default_one")]
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub monitoring: bool,
}

fn default_audio_device() -> String {
    "default".to_string()
}

impl Default for AudioChannelConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            device: default_audio_device(),
            volume: 1.0,
            muted: false,
            monitoring: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AudioConfig {
    #[serde(default)]
    pub mic: AudioChannelConfig,
    #[serde(default)]
    pub desktop: AudioChannelConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_server_host")]
    pub server_host: String,
    #[serde(default = "default_server_port")]
    pub server_port: u16,

    #[serde(default)]
    pub input: InputConfig,

    #[serde(default)]
    pub encoding: EncodingConfig,

    #[serde(default)]
    pub audio: AudioConfig,

    #[serde(default)]
    pub twitch: PlatformConfig,

    #[serde(default)]
    pub youtube: PlatformConfig,

    #[serde(default)]
    pub twitter: PlatformConfig,

    #[serde(default = "default_scenes")]
    pub scenes: Vec<Scene>,

    #[serde(default = "default_active_scene")]
    pub active_scene_id: String,

    #[serde(default)]
    pub active_source_id: Option<String>,

    #[serde(default)]
    pub transition: TransitionKind,

    #[serde(default = "default_transition_ms")]
    pub transition_duration_ms: u32,

    /// Carpeta donde se guardan las grabaciones. Vacía usa Vídeos/Pingulive.
    #[serde(default)]
    pub recordings_dir: String,

    #[serde(default)]
    pub agent_api_enabled: bool,

    #[serde(default)]
    pub agent_api_token: String,
}

fn default_server_host() -> String {
    "127.0.0.1".to_string()
}
fn default_server_port() -> u16 {
    8080
}
fn default_transition_ms() -> u32 {
    250
}

fn default_scenes() -> Vec<Scene> {
    vec![Scene {
        id: "scene-1".to_string(),
        name: "Escena 1".to_string(),
        sources: vec![Source {
            id: "source-1".to_string(),
            name: "Captura de pantalla".to_string(),
            kind: "screen_capture".to_string(),
            enabled: true,
            transform: SourceTransform::default(),
            settings: SourceSettings::default(),
        }],
    }]
}

fn default_active_scene() -> String {
    "scene-1".to_string()
}

#[cfg(target_os = "linux")]
fn platform_config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

#[cfg(target_os = "windows")]
fn platform_config_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
}

#[cfg(target_os = "macos")]
fn platform_config_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support"))
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server_host: default_server_host(),
            server_port: default_server_port(),
            input: InputConfig::default(),
            encoding: EncodingConfig::default(),
            audio: AudioConfig::default(),
            twitch: PlatformConfig {
                name: "Twitch".to_string(),
                enabled: false,
                rtmp_url: "rtmp://live.twitch.tv/app".to_string(),
                stream_key: String::new(),
            },
            youtube: PlatformConfig {
                name: "YouTube".to_string(),
                enabled: false,
                rtmp_url: "rtmp://a.rtmp.youtube.com/live2".to_string(),
                stream_key: String::new(),
            },
            twitter: PlatformConfig {
                name: "X (Twitter)".to_string(),
                enabled: false,
                rtmp_url: "rtmps://ca.pscp.tv:443/x".to_string(),
                stream_key: String::new(),
            },
            scenes: default_scenes(),
            active_scene_id: default_active_scene(),
            active_source_id: None,
            transition: TransitionKind::default(),
            transition_duration_ms: default_transition_ms(),
            recordings_dir: String::new(),
            agent_api_enabled: false,
            agent_api_token: String::new(),
        }
    }
}

#[cfg(unix)]
fn write_config_file(path: &Path, content: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(content.as_bytes())
}

#[cfg(not(unix))]
fn write_config_file(path: &Path, content: &str) -> std::io::Result<()> {
    std::fs::write(path, content)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputConfig {
    /// Input source type: "scene", "rtmp", "file", "test"
    #[serde(default = "default_input_type")]
    pub kind: String,

    /// For kind="rtmp": RTMP URL; for kind="file": path to a media file
    #[serde(default = "default_input_url")]
    pub url: String,
}

fn default_input_type() -> String {
    "scene".to_string()
}
fn default_input_url() -> String {
    "rtmp://127.0.0.1:1935/live/stream".to_string()
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            kind: default_input_type(),
            url: default_input_url(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingEncoder {
    Cpu,
    Gpu,
}

impl Default for RecordingEncoder {
    fn default() -> Self {
        Self::Cpu
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingFormat {
    Mp4,
    Mkv,
}

impl Default for RecordingFormat {
    fn default() -> Self {
        Self::Mp4
    }
}

impl RecordingFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncodingConfig {
    #[serde(default = "default_video_bitrate")]
    pub video_bitrate: String,
    #[serde(default = "default_recording_video_bitrate")]
    pub recording_video_bitrate: String,
    #[serde(default = "default_audio_bitrate")]
    pub audio_bitrate: String,
    #[serde(default = "default_resolution")]
    pub resolution: String,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_preset")]
    pub preset: String,
    #[serde(default = "default_ffmpeg")]
    pub ffmpeg_path: String,
    /// Frame rate for preview / COSMIC capture (1-60).
    #[serde(default = "default_capture_fps")]
    pub capture_fps: u32,
    /// Encoder used for live streaming.
    #[serde(default)]
    pub stream_encoder: RecordingEncoder,
    /// Encoder used for local recordings.
    #[serde(default)]
    pub recording_encoder: RecordingEncoder,
    /// Container format for local recordings.
    #[serde(default)]
    pub recording_format: RecordingFormat,
}

fn default_video_bitrate() -> String {
    "4500k".to_string()
}
fn default_recording_video_bitrate() -> String {
    "12000k".to_string()
}
fn default_audio_bitrate() -> String {
    "160k".to_string()
}
fn default_resolution() -> String {
    "1920x1080".to_string()
}
fn default_fps() -> u32 {
    30
}
fn default_preset() -> String {
    "veryfast".to_string()
}
fn default_ffmpeg() -> String {
    // Keep the config portable; actual binary resolution is done at runtime.
    "ffmpeg".to_string()
}
fn default_capture_fps() -> u32 {
    60
}

impl Default for EncodingConfig {
    fn default() -> Self {
        Self {
            video_bitrate: default_video_bitrate(),
            recording_video_bitrate: default_recording_video_bitrate(),
            audio_bitrate: default_audio_bitrate(),
            resolution: default_resolution(),
            fps: default_fps(),
            preset: default_preset(),
            ffmpeg_path: default_ffmpeg(),
            capture_fps: default_capture_fps(),
            stream_encoder: RecordingEncoder::default(),
            recording_encoder: RecordingEncoder::default(),
            recording_format: RecordingFormat::default(),
        }
    }
}

impl EncodingConfig {
    /// Parses `resolution` into valid even positive `(width, height)` for H.264/YUV420p.
    pub fn parsed_resolution(&self) -> (u32, u32) {
        let normalized = self.resolution.trim().replace('x', ":").replace('X', ":");
        if let Some((w_str, h_str)) = normalized.split_once(':') {
            if let (Ok(w), Ok(h)) = (w_str.trim().parse::<u32>(), h_str.trim().parse::<u32>()) {
                let w = (w.clamp(160, 3840) / 2) * 2;
                let h = (h.clamp(120, 2160) / 2) * 2;
                if w >= 160 && h >= 120 {
                    return (w, h);
                }
            }
        }
        (1920, 1080)
    }

    pub fn clamped_fps(&self) -> u32 {
        self.fps.clamp(1, 60)
    }

    pub fn clamped_capture_fps(&self) -> u32 {
        self.capture_fps.clamp(1, 60)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PlatformConfig {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub rtmp_url: String,
    #[serde(default)]
    pub stream_key: String,
}

impl PlatformConfig {
    pub fn is_ready(&self) -> bool {
        self.enabled && !self.rtmp_url.trim().is_empty() && !self.stream_key.trim().is_empty()
    }

    pub fn full_rtmp_url(&self) -> String {
        let base = self.rtmp_url.trim_end_matches('/');
        let key = self.stream_key.trim();
        format!("{}/{}", base, key)
    }

    pub fn masked_key(&self) -> String {
        let key = self.stream_key.trim();
        if key.is_empty() {
            return String::new();
        }
        if key.len() <= 4 {
            return "****".to_string();
        }
        let tail = &key[key.len() - 4..];
        format!("****{}", tail)
    }
}

impl AppConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path).with_context(|| {
            format!(
                "No se pudo leer el archivo de configuración: {}",
                path.display()
            )
        })?;
        let mut cfg: Self = toml::from_str(&content)
            .with_context(|| format!("Configuración TOML inválida: {}", path.display()))?;
        cfg.ensure_scenes();
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let content =
            toml::to_string_pretty(self).context("No se pudo serializar la configuración")?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).with_context(|| {
                    format!("No se pudo crear el directorio: {}", parent.display())
                })?;
            }
        }
        let tmp_path = path.with_extension("toml.tmp");
        if write_config_file(&tmp_path, &content).is_ok()
            && std::fs::rename(&tmp_path, path).is_ok()
        {
            return Ok(());
        }
        let _ = std::fs::remove_file(&tmp_path);
        write_config_file(path, &content)
            .with_context(|| format!("No se pudo escribir la configuración: {}", path.display()))?;
        Ok(())
    }

    pub fn default_path() -> PathBuf {
        let local = PathBuf::from("config.toml");
        if local.exists() {
            return local;
        }
        if let Some(dir) = platform_config_dir() {
            let app_dir = dir.join("pingulive");
            let app_path = app_dir.join("config.toml");
            if app_path.exists() {
                return app_path;
            }
            // Prefer local config.toml if current dir is writable (dev mode), otherwise app dir.
            if std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .open(&local)
                .is_ok()
            {
                let _ = std::fs::remove_file(&local);
                return local;
            }
            return app_path;
        }
        local
    }

    pub fn enabled_platforms(&self) -> Vec<&PlatformConfig> {
        let mut out = Vec::new();
        if self.twitch.is_ready() {
            out.push(&self.twitch);
        }
        if self.youtube.is_ready() {
            out.push(&self.youtube);
        }
        if self.twitter.is_ready() {
            out.push(&self.twitter);
        }
        out
    }

    pub fn platform_by_key_mut(&mut self, key: &str) -> Option<&mut PlatformConfig> {
        match key {
            "twitch" => Some(&mut self.twitch),
            "youtube" => Some(&mut self.youtube),
            "twitter" | "x" => Some(&mut self.twitter),
            _ => None,
        }
    }

    pub fn ensure_scenes(&mut self) {
        if self.scenes.is_empty() {
            self.scenes = default_scenes();
            self.active_scene_id = default_active_scene();
        }
        if !self.scenes.iter().any(|s| s.id == self.active_scene_id) {
            self.active_scene_id = self.scenes[0].id.clone();
        }
        if self.twitch.name.is_empty() {
            self.twitch.name = "Twitch".to_string();
        }
        if self.youtube.name.is_empty() {
            self.youtube.name = "YouTube".to_string();
        }
        if self.twitter.name.is_empty() {
            self.twitter.name = "X (Twitter)".to_string();
        }
    }

    pub fn active_scene(&self) -> Option<&Scene> {
        self.scenes
            .iter()
            .find(|s| s.id == self.active_scene_id)
            .or_else(|| self.scenes.first())
    }

    pub fn add_scene(&mut self, name: String) -> Scene {
        let id = unique_id("scene");
        let scene = Scene {
            id: id.clone(),
            name,
            sources: vec![],
        };
        self.scenes.push(scene.clone());
        self.active_scene_id = id;
        self.active_source_id = None;
        scene
    }

    pub fn rename_scene(&mut self, scene_id: &str, name: String) -> bool {
        let Some(scene) = self.scenes.iter_mut().find(|s| s.id == scene_id) else {
            return false;
        };
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return false;
        }
        scene.name = trimmed.to_string();
        true
    }

    pub fn remove_scene(&mut self, scene_id: &str) -> bool {
        if self.scenes.len() <= 1 {
            return false;
        }
        let before = self.scenes.len();
        self.scenes.retain(|s| s.id != scene_id);
        let removed = self.scenes.len() != before;
        if removed && self.active_scene_id == scene_id {
            self.active_scene_id = self.scenes[0].id.clone();
            self.active_source_id = self
                .scenes
                .first()
                .and_then(|s| s.sources.iter().find(|src| src.enabled))
                .map(|src| src.id.clone());
        }
        removed
    }

    pub fn set_active_scene(&mut self, scene_id: &str) -> bool {
        if self.scenes.iter().any(|s| s.id == scene_id) {
            self.active_scene_id = scene_id.to_string();
            if !self.active_scene().is_some_and(|scene| {
                scene.sources.iter().any(|source| {
                    Some(source.id.as_str()) == self.active_source_id.as_deref() && source.enabled
                })
            }) {
                self.active_source_id = self
                    .active_scene()
                    .and_then(|scene| scene.sources.iter().find(|source| source.enabled))
                    .map(|source| source.id.clone());
            }
            return true;
        }
        false
    }

    pub fn active_capture_source(&self) -> Option<&Source> {
        let scene = self.active_scene()?;
        self.active_source_id
            .as_deref()
            .and_then(|source_id| {
                scene.sources.iter().find(|source| {
                    source.id == source_id
                        && source.enabled
                        && matches!(source.kind.as_str(), "screen_capture" | "window_capture")
                })
            })
            .or_else(|| {
                scene.sources.iter().find(|source| {
                    source.enabled
                        && matches!(source.kind.as_str(), "screen_capture" | "window_capture")
                })
            })
    }

    pub fn set_active_source(&mut self, source_id: &str) -> bool {
        let Some(scene) = self.active_scene() else {
            return false;
        };
        if scene.sources.iter().any(|source| source.id == source_id) {
            self.active_source_id = Some(source_id.to_string());
            return true;
        }
        false
    }

    pub fn add_source_to_scene(
        &mut self,
        scene_id: &str,
        name: String,
        kind: String,
        transform: Option<SourceTransform>,
        settings: Option<SourceSettings>,
    ) -> Option<Source> {
        let scene = self.scenes.iter_mut().find(|s| s.id == scene_id)?;
        let default_transform = match kind.as_str() {
            "camera" => SourceTransform::pip_bottom_right(),
            "image" => SourceTransform {
                x: 0.03,
                y: 0.04,
                width: 0.22,
                height: 0.22,
                opacity: 1.0,
                fit_mode: FitMode::Contain,
            },
            "text" => SourceTransform {
                x: 0.05,
                y: 0.82,
                width: 0.90,
                height: 0.14,
                opacity: 1.0,
                fit_mode: FitMode::Contain,
            },
            _ => SourceTransform::default(),
        };
        let source = Source {
            id: unique_id("source"),
            name,
            kind,
            enabled: true,
            transform: transform.unwrap_or(default_transform).clamped(),
            settings: settings.unwrap_or_default(),
        };
        scene.sources.push(source.clone());
        if self.active_scene_id == scene_id {
            self.active_source_id = Some(source.id.clone());
        }
        Some(source)
    }

    pub fn update_source(
        &mut self,
        scene_id: &str,
        source_id: &str,
        name: Option<String>,
        transform: Option<SourceTransform>,
        settings: Option<SourceSettings>,
    ) -> bool {
        let Some(scene) = self.scenes.iter_mut().find(|s| s.id == scene_id) else {
            return false;
        };
        let Some(source) = scene.sources.iter_mut().find(|s| s.id == source_id) else {
            return false;
        };
        if let Some(new_name) = name {
            let trimmed = new_name.trim();
            if !trimmed.is_empty() {
                source.name = trimmed.to_string();
            }
        }
        if let Some(t) = transform {
            source.transform = t.clamped();
        }
        if let Some(s) = settings {
            source.settings = s;
        }
        true
    }

    pub fn move_source(&mut self, scene_id: &str, source_id: &str, delta: i32) -> bool {
        let Some(scene) = self.scenes.iter_mut().find(|s| s.id == scene_id) else {
            return false;
        };
        let Some(idx) = scene.sources.iter().position(|s| s.id == source_id) else {
            return false;
        };
        let target = idx as isize + delta as isize;
        if target < 0 || target >= scene.sources.len() as isize {
            return false;
        }
        scene.sources.swap(idx, target as usize);
        true
    }

    pub fn remove_source(&mut self, scene_id: &str, source_id: &str) -> bool {
        let Some(scene) = self.scenes.iter_mut().find(|s| s.id == scene_id) else {
            return false;
        };
        let before = scene.sources.len();
        scene.sources.retain(|s| s.id != source_id);
        let removed = scene.sources.len() != before;
        if removed && self.active_source_id.as_deref() == Some(source_id) {
            self.active_source_id = self
                .active_scene()
                .and_then(|scene| scene.sources.iter().find(|source| source.enabled))
                .map(|source| source.id.clone());
        }
        removed
    }

    pub fn toggle_source(&mut self, scene_id: &str, source_id: &str) -> bool {
        let Some(scene) = self.scenes.iter_mut().find(|s| s.id == scene_id) else {
            return false;
        };
        let Some(source) = scene.sources.iter_mut().find(|s| s.id == source_id) else {
            return false;
        };
        source.enabled = !source.enabled;
        let enabled = source.enabled;
        if !enabled && self.active_source_id.as_deref() == Some(source_id) {
            self.active_source_id = self
                .active_scene()
                .and_then(|scene| scene.sources.iter().find(|source| source.enabled))
                .map(|source| source.id.clone());
        }
        true
    }
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_restores_capture_preferences() {
        let mut config = AppConfig::default();
        config.scenes[0].sources[0].settings.display = Some("DP-3".to_string());
        config.encoding.capture_fps = 24;
        config.encoding.recording_encoder = RecordingEncoder::Gpu;
        config.encoding.recording_video_bitrate = "14000k".to_string();
        let path = std::env::temp_dir().join(format!("pingulive-config-{}.toml", now_ms()));

        config.save(&path).unwrap();
        let loaded = AppConfig::load(&path).unwrap();

        assert_eq!(
            loaded.scenes[0].sources[0].settings.display.as_deref(),
            Some("DP-3")
        );
        assert_eq!(loaded.encoding.capture_fps, 24);
        assert_eq!(loaded.encoding.recording_encoder, RecordingEncoder::Gpu);
        assert_eq!(loaded.encoding.recording_video_bitrate, "14000k");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn agent_api_settings_persist_and_config_file_is_private() {
        let mut config = AppConfig::default();
        config.agent_api_enabled = true;
        config.agent_api_token = "test-agent-token".to_string();
        let path = std::env::temp_dir().join(format!("pingulive-agent-config-{}.toml", now_ms()));

        config.save(&path).unwrap();
        let loaded = AppConfig::load(&path).unwrap();

        assert!(loaded.agent_api_enabled);
        assert_eq!(loaded.agent_api_token, "test-agent-token");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn older_configurations_keep_the_agent_api_disabled() {
        let config: AppConfig = toml::from_str("").unwrap();
        assert!(!config.agent_api_enabled);
        assert!(config.agent_api_token.is_empty());
    }

    #[test]
    fn older_encoding_config_gets_high_quality_recording_bitrate() {
        let config: EncodingConfig = toml::from_str("video_bitrate = \"4500k\"").unwrap();

        assert_eq!(config.video_bitrate, "4500k");
        assert_eq!(config.recording_video_bitrate, "12000k");
    }

    #[test]
    fn masked_key_is_empty_when_unset() {
        let p = PlatformConfig::default();
        assert_eq!(p.masked_key(), "");
        let p2 = PlatformConfig {
            stream_key: "live_123456".to_string(),
            ..Default::default()
        };
        assert_eq!(p2.masked_key(), "****3456");
    }

    #[test]
    fn parses_even_resolution_with_fallback() {
        let mut enc = EncodingConfig::default();
        assert_eq!(enc.parsed_resolution(), (1920, 1080));
        enc.resolution = "1921x1081".to_string();
        assert_eq!(enc.parsed_resolution(), (1920, 1080));
        enc.resolution = "invalid".to_string();
        assert_eq!(enc.parsed_resolution(), (1920, 1080));
    }

    #[test]
    fn unique_ids_never_collide_in_burst() {
        let a = unique_id("source");
        let b = unique_id("source");
        assert_ne!(a, b);
    }

    #[test]
    fn reorders_and_renames_sources() {
        let mut cfg = AppConfig::default();
        let s1 = cfg.scenes[0].sources[0].id.clone();
        let s2 = cfg
            .add_source_to_scene(
                "scene-1",
                "Webcam".to_string(),
                "camera".to_string(),
                None,
                None,
            )
            .unwrap()
            .id;
        assert!(cfg.move_source("scene-1", &s2, -1));
        assert_eq!(cfg.scenes[0].sources[0].id, s2);
        assert_eq!(cfg.scenes[0].sources[1].id, s1);
        assert!(cfg.rename_scene("scene-1", "Principal".to_string()));
        assert_eq!(cfg.scenes[0].name, "Principal");
    }
}
