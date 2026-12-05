use crate::config::{AppConfig, FitMode, Scene, Source, SourceTransform, TransitionKind};
use crate::window_capture::{self, CaptureHandle, PortalCaptureKind, RawVideoFrame};
use anyhow::{anyhow, Context, Result};
use bytes::Bytes;
use image::{codecs::jpeg::JpegEncoder, imageops::FilterType, ExtendedColorType, GenericImageView};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::{watch, Mutex, Notify};
use tokio::task::JoinHandle;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaptureTarget {
    pub id: String,
    pub name: String,
    pub display: String,
    pub geometry: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl CaptureTarget {
    pub fn whole(display: String, width: u32, height: u32) -> Self {
        Self {
            id: "whole".to_string(),
            name: format!("Pantalla completa ({}x{})", width, height),
            display,
            geometry: format!("{}x{}", width, height),
            x: 0,
            y: 0,
            width,
            height,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CameraDevice {
    pub id: String,
    pub name: String,
}

pub fn list_camera_devices() -> Vec<CameraDevice> {
    let mut devices = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/video4linux") else {
        return devices;
    };
    let mut items: Vec<(u32, CameraDevice)> = Vec::new();
    for entry in entries.flatten() {
        let dir_name = entry.file_name().to_string_lossy().to_string();
        let Some(idx_str) = dir_name.strip_prefix("video") else {
            continue;
        };
        let Ok(idx) = idx_str.parse::<u32>() else {
            continue;
        };
        let dev_path = format!("/dev/{dir_name}");
        if !std::path::Path::new(&dev_path).exists() {
            continue;
        }
        let name_path = entry.path().join("name");
        let label = std::fs::read_to_string(name_path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| dev_path.clone());
        items.push((
            idx,
            CameraDevice {
                id: dev_path.clone(),
                name: format!("{label} ({dev_path})"),
            },
        ));
    }
    items.sort_by_key(|(idx, _)| *idx);
    for (_, dev) in items {
        devices.push(dev);
    }
    devices
}

pub type FrameSlot = Arc<RwLock<Option<RawVideoFrame>>>;

#[derive(Clone, PartialEq, Eq)]
struct ProducerSignature {
    kind: String,
    display: Option<String>,
    device: Option<String>,
    path: Option<String>,
    text: Option<String>,
    font_size: Option<u32>,
    color: Option<String>,
    bg_color: Option<String>,
    loop_media: Option<bool>,
    canvas_size: (u32, u32),
}

impl ProducerSignature {
    fn from_source(source: &Source, canvas_size: (u32, u32)) -> Self {
        Self {
            kind: source.kind.clone(),
            display: source.settings.display.clone(),
            device: source.settings.device.clone(),
            path: source.settings.path.clone(),
            text: source.settings.text.clone(),
            font_size: source.settings.font_size,
            color: source.settings.color.clone(),
            bg_color: source.settings.bg_color.clone(),
            loop_media: source.settings.loop_media,
            canvas_size,
        }
    }
}

enum ProducerBackend {
    Task {
        cancelled: Arc<AtomicBool>,
        handle: JoinHandle<()>,
    },
    Portal {
        handle: CaptureHandle,
    },
    Static,
}

impl ProducerBackend {
    async fn stop(self) {
        match self {
            ProducerBackend::Task { cancelled, handle } => {
                cancelled.store(true, Ordering::Release);
                handle.abort();
                let _ = handle.await;
            }
            ProducerBackend::Portal { handle } => {
                handle.cancel();
                if let Err(err) = handle.close().await {
                    tracing::warn!("Error cerrando sesión portal: {err:#}");
                }
            }
            ProducerBackend::Static => {}
        }
    }
}

struct RunningProducer {
    signature: ProducerSignature,
    slot: FrameSlot,
    backend: ProducerBackend,
}

#[derive(Clone)]
pub struct CompositedOutput {
    pub seq: u64,
    pub frame: RawVideoFrame,
}

struct TransitionState {
    from_frame: RawVideoFrame,
    started_at: Instant,
    duration: Duration,
}

struct CompositorSnapshot {
    scene: Scene,
    canvas_size: (u32, u32),
    transition: Option<TransitionState>,
    last_frame: Option<RawVideoFrame>,
}

#[derive(Clone)]
pub struct Compositor {
    producers: Arc<Mutex<HashMap<String, RunningProducer>>>,
    active_scene_state: Arc<RwLock<CompositorSnapshot>>,
    output_tx: watch::Sender<Option<CompositedOutput>>,
    _output_keeper: Arc<watch::Receiver<Option<CompositedOutput>>>,
    jpeg_tx: watch::Sender<Bytes>,
    _jpeg_keeper: Arc<watch::Receiver<Bytes>>,
    jpeg_cache: Arc<std::sync::Mutex<(u64, Bytes)>>,
    stream_fps: Arc<AtomicU32>,
    capture_fps: Arc<AtomicU32>,
    portal_fps: Arc<AtomicU32>,
    stream_active: Arc<AtomicBool>,
    recording_active: Arc<AtomicBool>,
    last_preview_demand_ms: Arc<AtomicU64>,
    active_mjpeg_clients: Arc<AtomicU32>,
    portal_active_sources: Arc<RwLock<HashSet<String>>>,
    notify: Arc<Notify>,
    ffmpeg_path: Arc<RwLock<String>>,
    display_env: String,
    portal_lock: Arc<Mutex<()>>,
}

impl Compositor {
    pub fn new(config: &AppConfig, display_env: String) -> Self {
        let canvas_size = config.encoding.parsed_resolution();
        let scene = config
            .active_scene()
            .cloned()
            .unwrap_or_else(|| Scene {
                id: "scene-1".to_string(),
                name: "Escena 1".to_string(),
                sources: vec![],
            });
        let (output_tx, output_rx) = watch::channel(None);
        let (jpeg_tx, jpeg_rx) = watch::channel(Bytes::new());
        Self {
            producers: Arc::new(Mutex::new(HashMap::new())),
            active_scene_state: Arc::new(RwLock::new(CompositorSnapshot {
                scene,
                canvas_size,
                transition: None,
                last_frame: None,
            })),
            output_tx,
            _output_keeper: Arc::new(output_rx),
            jpeg_tx,
            _jpeg_keeper: Arc::new(jpeg_rx),
            jpeg_cache: Arc::new(std::sync::Mutex::new((0, Bytes::new()))),
            stream_fps: Arc::new(AtomicU32::new(config.encoding.clamped_fps())),
            capture_fps: Arc::new(AtomicU32::new(config.encoding.clamped_capture_fps())),
            portal_fps: Arc::new(AtomicU32::new(config.encoding.clamped_capture_fps())),
            stream_active: Arc::new(AtomicBool::new(false)),
            recording_active: Arc::new(AtomicBool::new(false)),
            last_preview_demand_ms: Arc::new(AtomicU64::new(now_epoch_ms())),
            active_mjpeg_clients: Arc::new(AtomicU32::new(0)),
            portal_active_sources: Arc::new(RwLock::new(HashSet::new())),
            notify: Arc::new(Notify::new()),
            ffmpeg_path: Arc::new(RwLock::new(config.encoding.ffmpeg_path.clone())),
            display_env,
            portal_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn set_stream_active(&self, active: bool) {
        self.stream_active.store(active, Ordering::Release);
        self.update_portal_fps();
        self.notify.notify_one();
    }

    pub fn set_recording_active(&self, active: bool) {
        self.recording_active.store(active, Ordering::Release);
        self.update_portal_fps();
        self.notify.notify_one();
    }

    fn update_portal_fps(&self) {
        let fps = if self.stream_active.load(Ordering::Relaxed)
            || self.recording_active.load(Ordering::Relaxed)
        {
            self.stream_fps.load(Ordering::Relaxed).clamp(1, 60)
        } else {
            self.capture_fps.load(Ordering::Relaxed).clamp(1, 60)
        };
        self.portal_fps.store(fps, Ordering::Relaxed);
    }

    pub fn touch_preview_demand(&self) {
        self.last_preview_demand_ms
            .store(now_epoch_ms(), Ordering::Relaxed);
        self.notify.notify_one();
    }

    pub fn add_mjpeg_client(&self) -> MjpegClientGuard {
        self.active_mjpeg_clients.fetch_add(1, Ordering::Relaxed);
        self.touch_preview_demand();
        MjpegClientGuard {
            counter: Arc::clone(&self.active_mjpeg_clients),
        }
    }

    pub fn subscribe_output(&self) -> watch::Receiver<Option<CompositedOutput>> {
        self.output_tx.subscribe()
    }

    pub fn subscribe_jpeg(&self) -> watch::Receiver<Bytes> {
        self.jpeg_tx.subscribe()
    }

    pub fn latest_output(&self) -> Option<CompositedOutput> {
        self.output_tx.borrow().clone()
    }

    pub fn is_portal_active(&self, source_id: &str) -> bool {
        self.portal_active_sources
            .read()
            .map(|set| set.contains(source_id))
            .unwrap_or(false)
    }

    pub fn active_portal_sources(&self) -> Vec<String> {
        self.portal_active_sources
            .read()
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn latest_jpeg(&self) -> Option<(u64, Bytes)> {
        self.touch_preview_demand();
        let output = self.output_tx.borrow().clone()?;
        {
            let cache = self.jpeg_cache.lock().ok()?;
            if cache.0 == output.seq && !cache.1.is_empty() {
                return Some(cache.clone());
            }
        }
        let encoded = encode_preview_jpeg(&output.frame).ok()?;
        let bytes = Bytes::from(encoded);
        if let Ok(mut cache) = self.jpeg_cache.lock() {
            *cache = (output.seq, bytes.clone());
        }
        Some((output.seq, bytes))
    }

    fn has_preview_demand(&self) -> bool {
        if self.active_mjpeg_clients.load(Ordering::Relaxed) > 0 {
            return true;
        }
        let last = self.last_preview_demand_ms.load(Ordering::Relaxed);
        now_epoch_ms().saturating_sub(last) <= 3000
    }

    pub fn current_target_fps(&self) -> u32 {
        if self.stream_active.load(Ordering::Relaxed)
            || self.recording_active.load(Ordering::Relaxed)
        {
            self.stream_fps.load(Ordering::Relaxed).clamp(1, 60)
        } else {
            self.capture_fps.load(Ordering::Relaxed).clamp(1, 60)
        }
    }

    /// Synchronizes active scene, encoding dimensions, and source producers.
    pub async fn sync_config(&self, config: &AppConfig) {
        let canvas_size = config.encoding.parsed_resolution();
        self.stream_fps
            .store(config.encoding.clamped_fps(), Ordering::Relaxed);
        self.capture_fps
            .store(config.encoding.clamped_capture_fps(), Ordering::Relaxed);
        self.update_portal_fps();
        if let Ok(mut path) = self.ffmpeg_path.write() {
            *path = config.encoding.ffmpeg_path.clone();
        }

        let new_scene = config.active_scene().cloned().unwrap_or_else(|| Scene {
            id: "scene-1".to_string(),
            name: "Escena 1".to_string(),
            sources: vec![],
        });

        {
            let mut snap = self.active_scene_state.write().unwrap();
            let scene_changed = snap.scene.id != new_scene.id;
            if scene_changed
                && config.transition == TransitionKind::Fade
                && config.transition_duration_ms > 0
            {
                if let Some(prev) = snap.last_frame.clone() {
                    snap.transition = Some(TransitionState {
                        from_frame: prev,
                        started_at: Instant::now(),
                        duration: Duration::from_millis(
                            config.transition_duration_ms.clamp(50, 2000) as u64,
                        ),
                    });
                }
            }
            snap.scene = new_scene.clone();
            snap.canvas_size = canvas_size;
        }

        let desired: HashMap<String, &Source> = new_scene
            .sources
            .iter()
            .filter(|s| s.enabled)
            .map(|s| (s.id.clone(), s))
            .collect();

        let mut to_stop = Vec::new();
        let mut to_start: Vec<Source> = Vec::new();
        {
            let mut producers = self.producers.lock().await;
            let existing_keys: Vec<String> = producers.keys().cloned().collect();
            for id in existing_keys {
                match desired.get(&id) {
                    None => {
                        if let Some(p) = producers.remove(&id) {
                            to_stop.push((id, p));
                        }
                    }
                    Some(src) => {
                        let sig = ProducerSignature::from_source(src, canvas_size);
                        let keep = producers
                            .get(&id)
                            .is_some_and(|p| p.signature == sig);
                        if !keep {
                            // Preserve active portal session if it's window_capture or portal screen_capture with same kind
                            let is_portal = producers
                                .get(&id)
                                .is_some_and(|p| matches!(p.backend, ProducerBackend::Portal { .. }));
                            if is_portal && producers.get(&id).is_some_and(|p| p.signature.kind == src.kind) {
                                if let Some(p) = producers.get_mut(&id) {
                                    p.signature = sig;
                                }
                            } else if let Some(p) = producers.remove(&id) {
                                to_stop.push((id, p));
                                to_start.push((*src).clone());
                            }
                        }
                    }
                }
            }

            for (id, src) in &desired {
                if !producers.contains_key(id) {
                    to_start.push((*src).clone());
                }
            }
        }

        for (id, p) in to_stop {
            if let Ok(mut set) = self.portal_active_sources.write() {
                set.remove(&id);
            }
            p.backend.stop().await;
        }

        for src in to_start {
            self.start_producer_for_source(&src, canvas_size).await;
        }

        self.notify.notify_one();
    }

    async fn start_producer_for_source(&self, source: &Source, canvas_size: (u32, u32)) {
        if source.kind == "screen_capture"
            && is_wayland_session()
            && source
                .settings
                .restore_token
                .as_deref()
                .is_some_and(|token| !token.trim().is_empty())
        {
            match self.start_portal_for_source(source, canvas_size).await {
                Ok(_) => return,
                Err(error) => {
                    tracing::warn!(
                        "No se pudo restaurar la captura de monitor PipeWire; se usará la captura COSMIC: {error:#}"
                    );
                }
            }
        }

        if source.kind == "window_capture" {
            // Window capture waits for explicit portal picker unless user invokes it.
            return;
        }
        let slot: FrameSlot = Arc::new(RwLock::new(None));
        let sig = ProducerSignature::from_source(source, canvas_size);
        let ffmpeg_path = self
            .ffmpeg_path
            .read()
            .map(|s| s.clone())
            .unwrap_or_else(|_| "ffmpeg".to_string());
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel_clone = Arc::clone(&cancelled);
        let slot_clone = Arc::clone(&slot);

        let backend = match source.kind.as_str() {
            "screen_capture" => {
                let target_id = source.settings.display.clone();
                let display_env = self.display_env.clone();
                let fps = Arc::clone(&self.capture_fps);
                let stream_fps = Arc::clone(&self.stream_fps);
                let stream_active = Arc::clone(&self.stream_active);
                let recording_active = Arc::clone(&self.recording_active);
                let notify = Arc::clone(&self.notify);
                let handle = tokio::spawn(async move {
                    run_screen_capture_producer(
                        slot_clone,
                        display_env,
                        target_id,
                        fps,
                        stream_fps,
                        stream_active,
                        recording_active,
                        ffmpeg_path,
                        cancel_clone,
                        notify,
                    )
                    .await;
                });
                ProducerBackend::Task { cancelled, handle }
            }
            "camera" => {
                let device = source
                    .settings
                    .device
                    .clone()
                    .filter(|d| !d.trim().is_empty())
                    .unwrap_or_else(|| "/dev/video0".to_string());
                let handle = tokio::spawn(async move {
                    run_ffmpeg_raw_producer(
                        slot_clone,
                        ffmpeg_path,
                        vec![
                            "-f".into(),
                            "v4l2".into(),
                            "-framerate".into(),
                            "30".into(),
                            "-i".into(),
                            device,
                            "-vf".into(),
                            "scale=1280:720:force_original_aspect_ratio=decrease,pad=1280:720:(ow-iw)/2:(oh-ih)/2".into(),
                        ],
                        1280,
                        720,
                        cancel_clone,
                        "camera",
                    )
                    .await;
                });
                ProducerBackend::Task { cancelled, handle }
            }
            "media" => {
                let path = source.settings.path.clone().unwrap_or_default();
                let loop_media = source.settings.loop_media.unwrap_or(true);
                let (w, h) = canvas_size;
                let handle = tokio::spawn(async move {
                    if path.trim().is_empty() {
                        return;
                    }
                    let mut args = vec!["-re".to_string()];
                    if loop_media {
                        args.extend(["-stream_loop".into(), "-1".into()]);
                    }
                    args.extend([
                        "-i".into(),
                        path,
                        "-vf".into(),
                        format!(
                            "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black@0"
                        ),
                    ]);
                    run_ffmpeg_raw_producer(
                        slot_clone,
                        ffmpeg_path,
                        args,
                        w,
                        h,
                        cancel_clone,
                        "media",
                    )
                    .await;
                });
                ProducerBackend::Task { cancelled, handle }
            }
            "image" => {
                if let Some(path) = source.settings.path.as_deref() {
                    if let Ok(frame) = load_image_frame(path) {
                        if let Ok(mut guard) = slot.write() {
                            *guard = Some(frame);
                        }
                    }
                }
                ProducerBackend::Static
            }
            "text" => {
                let text = source
                    .settings
                    .text
                    .clone()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| "Pingulive Studio".to_string());
                let font_size = source.settings.font_size.unwrap_or(48).clamp(12, 180);
                let color = source
                    .settings
                    .color
                    .clone()
                    .filter(|c| !c.trim().is_empty())
                    .unwrap_or_else(|| "#ffffff".to_string());
                let bg_color = source.settings.bg_color.clone();
                let handle = tokio::spawn(async move {
                    match render_text_frame(&ffmpeg_path, &text, font_size, &color, bg_color.as_deref()).await {
                        Ok(frame) => {
                            if let Ok(mut guard) = slot_clone.write() {
                                *guard = Some(frame);
                            }
                        }
                        Err(e) => tracing::warn!("Error renderizando fuente de texto: {e:#}"),
                    }
                });
                ProducerBackend::Task { cancelled, handle }
            }
            "color" => {
                let color_spec = source
                    .settings
                    .color
                    .as_deref()
                    .unwrap_or("#1d2230");
                let frame = if color_spec.eq_ignore_ascii_case("test") {
                    generate_test_bars_frame(640, 360)
                } else {
                    generate_solid_color_frame(parse_hex_rgba(color_spec))
                };
                if let Ok(mut guard) = slot.write() {
                    *guard = Some(frame);
                }
                ProducerBackend::Static
            }
            _ => ProducerBackend::Static,
        };

        let mut producers = self.producers.lock().await;
        producers.insert(
            source.id.clone(),
            RunningProducer {
                signature: sig,
                slot,
                backend,
            },
        );
    }

    /// Starts an interactive XDG Desktop Portal PipeWire capture for a `window_capture` or `screen_capture` source.
    pub async fn start_portal_for_source(
        &self,
        source: &Source,
        canvas_size: (u32, u32),
    ) -> Result<Option<String>> {
        let _guard = self.portal_lock.lock().await;
        let kind = match source.kind.as_str() {
            "window_capture" => PortalCaptureKind::Window,
            "screen_capture" => PortalCaptureKind::Monitor,
            _ => return Err(anyhow!("Esta fuente no soporta captura por portal PipeWire")),
        };

        let slot: FrameSlot = Arc::new(RwLock::new(None));
        let slot_for_cb = Arc::clone(&slot);
        let notify_for_cb = Arc::clone(&self.notify);
        let on_frame: window_capture::FrameCallback = Arc::new(move |frame| {
            if let Ok(mut guard) = slot_for_cb.write() {
                *guard = Some(frame);
            }
            notify_for_cb.notify_one();
        });

        let slot_for_end = Arc::clone(&slot);
        let portal_set_for_end = Arc::clone(&self.portal_active_sources);
        let source_id_for_end = source.id.clone();
        let on_ended: window_capture::EndedCallback = Box::new(move || {
            if let Ok(mut guard) = slot_for_end.write() {
                *guard = None;
            }
            if let Ok(mut set) = portal_set_for_end.write() {
                set.remove(&source_id_for_end);
            }
        });

        let fps_limit = Arc::clone(&self.portal_fps);
        let restore_token = source.settings.restore_token.clone();
        let handle = match window_capture::start_portal_capture(
            kind,
            restore_token.clone(),
            Arc::clone(&fps_limit),
            Arc::clone(&on_frame),
            on_ended,
        )
        .await
        {
            Ok(h) => h,
            Err(err) if restore_token.is_some() => {
                tracing::warn!("Reintentando portal sin restore_token previo: {err:#}");
                let slot_end2 = Arc::clone(&slot);
                let portal_set2 = Arc::clone(&self.portal_active_sources);
                let sid2 = source.id.clone();
                window_capture::start_portal_capture(
                    kind,
                    None,
                    fps_limit,
                    on_frame,
                    Box::new(move || {
                        if let Ok(mut g) = slot_end2.write() {
                            *g = None;
                        }
                        if let Ok(mut s) = portal_set2.write() {
                            s.remove(&sid2);
                        }
                    }),
                )
                .await?
            }
            Err(err) => return Err(err),
        };

        let new_token = handle.restore_token.clone();
        let sig = ProducerSignature::from_source(source, canvas_size);
        let previous = {
            let mut producers = self.producers.lock().await;
            producers.insert(
                source.id.clone(),
                RunningProducer {
                    signature: sig,
                    slot,
                    backend: ProducerBackend::Portal { handle },
                },
            )
        };
        if let Some(previous) = previous {
            previous.backend.stop().await;
        }
        if let Ok(mut set) = self.portal_active_sources.write() {
            set.insert(source.id.clone());
        }
        self.notify.notify_one();
        Ok(new_token)
    }

    pub async fn run_loop(&self) {
        let mut seq: u64 = 1;
        let mut canvas_buf: Vec<u8> = Vec::new();
        let mut fade_buf: Vec<u8> = Vec::new();

        loop {
            let need_render = self.stream_active.load(Ordering::Relaxed)
                || self.recording_active.load(Ordering::Relaxed)
                || self.has_preview_demand();

            if !need_render {
                tokio::select! {
                    _ = self.notify.notified() => {},
                    _ = tokio::time::sleep(Duration::from_millis(500)) => {},
                }
                continue;
            }

            let fps = self.current_target_fps();
            let frame_start = Instant::now();

            // Gather active scene + slots without holding async lock during CPU blitting.
            let (scene, canvas_size, transition_info) = {
                let mut snap = self.active_scene_state.write().unwrap();
                let transition = snap.transition.as_ref().and_then(|t| {
                    let elapsed = t.started_at.elapsed();
                    if elapsed >= t.duration {
                        None
                    } else {
                        let alpha = (elapsed.as_secs_f32() / t.duration.as_secs_f32()).clamp(0.0, 1.0);
                        Some((t.from_frame.clone(), alpha))
                    }
                });
                if transition.is_none() {
                    snap.transition = None;
                }
                (snap.scene.clone(), snap.canvas_size, transition)
            };

            let slots: Vec<(Source, Option<RawVideoFrame>)> = {
                let producers = self.producers.lock().await;
                scene
                    .sources
                    .iter()
                    .filter(|s| s.enabled)
                    .map(|src| {
                        let frame = producers
                            .get(&src.id)
                            .and_then(|p| p.slot.read().ok().and_then(|g| g.clone()));
                        (src.clone(), frame)
                    })
                    .collect()
            };

            let (cw, ch) = canvas_size;
            let expected_len = cw as usize * ch as usize * 4;
            if canvas_buf.len() != expected_len {
                canvas_buf.resize(expected_len, 0);
            }
            // Clear to opaque black background
            for px in canvas_buf.chunks_exact_mut(4) {
                px[0] = 5;
                px[1] = 7;
                px[2] = 12;
                px[3] = 255;
            }

            for (source, maybe_frame) in &slots {
                let Some(frame) = maybe_frame else {
                    continue;
                };
                blit_source(&mut canvas_buf, cw, ch, frame, &source.transform);
            }

            if let Some((from_frame, progress)) = transition_info {
                if fade_buf.len() != expected_len {
                    fade_buf.resize(expected_len, 0);
                }
                blend_frames(&from_frame, &canvas_buf, cw, ch, progress, &mut fade_buf);
                canvas_buf.copy_from_slice(&fade_buf);
            }

            let out_frame = RawVideoFrame {
                width: cw,
                height: ch,
                data: Arc::new(canvas_buf.clone()),
            };
            {
                let mut snap = self.active_scene_state.write().unwrap();
                snap.last_frame = Some(out_frame.clone());
            }

            let current_seq = seq;
            seq = seq.wrapping_add(1);
            let _ = self.output_tx.send(Some(CompositedOutput {
                seq: current_seq,
                frame: out_frame.clone(),
            }));

            // Only push JPEG to MJPEG stream if MJPEG viewers are connected.
            if self.active_mjpeg_clients.load(Ordering::Relaxed) > 0 {
                if let Ok(jpeg) = encode_preview_jpeg(&out_frame) {
                    let bytes = Bytes::from(jpeg);
                    if let Ok(mut cache) = self.jpeg_cache.lock() {
                        *cache = (current_seq, bytes.clone());
                    }
                    let _ = self.jpeg_tx.send(bytes);
                }
            }

            let frame_budget = Duration::from_secs_f64(1.0 / fps as f64);
            let elapsed = frame_start.elapsed();
            if elapsed < frame_budget {
                tokio::select! {
                    _ = tokio::time::sleep(frame_budget - elapsed) => {},
                    _ = self.notify.notified() => {},
                }
            } else {
                tokio::task::yield_now().await;
            }
        }
    }
}

pub struct MjpegClientGuard {
    counter: Arc<AtomicU32>,
}

impl Drop for MjpegClientGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn encode_preview_jpeg(frame: &RawVideoFrame) -> Result<Vec<u8>> {
    // Downscale preview if larger than 1280x720 to keep WebView rendering snappy.
    let (w, h, rgb) = if frame.width > 1280 || frame.height > 720 {
        let scale = (1280.0 / frame.width as f32).min(720.0 / frame.height as f32);
        let tw = ((frame.width as f32 * scale).round() as u32).max(2);
        let th = ((frame.height as f32 * scale).round() as u32).max(2);
        let rgb = downsample_rgba_to_rgb(frame, tw, th);
        (tw, th, rgb)
    } else {
        let mut rgb = Vec::with_capacity(frame.width as usize * frame.height as usize * 3);
        for px in frame.data.chunks_exact(4) {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
        }
        (frame.width, frame.height, rgb)
    };

    let mut encoded = Vec::with_capacity(64 * 1024);
    JpegEncoder::new_with_quality(&mut encoded, 80)
        .encode(&rgb, w, h, ExtendedColorType::Rgb8)
        .context("Error codificando preview JPEG")?;
    Ok(encoded)
}

fn downsample_rgba_to_rgb(frame: &RawVideoFrame, tw: u32, th: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(tw as usize * th as usize * 3);
    let sw = frame.width as usize;
    let sh = frame.height as usize;
    let x_step = (sw << 16) / tw as usize;
    let y_step = (sh << 16) / th as usize;
    let src = &frame.data;

    for dy in 0..th as usize {
        let sy = ((dy * y_step) >> 16).min(sh - 1);
        let row_off = sy * sw * 4;
        for dx in 0..tw as usize {
            let sx = ((dx * x_step) >> 16).min(sw - 1);
            let idx = row_off + sx * 4;
            out.push(src[idx]);
            out.push(src[idx + 1]);
            out.push(src[idx + 2]);
        }
    }
    out
}

pub fn compute_target_rect(
    canvas_w: u32,
    canvas_h: u32,
    src_w: u32,
    src_h: u32,
    transform: &SourceTransform,
) -> (i32, i32, u32, u32) {
    let box_x = (transform.x * canvas_w as f32).round() as i32;
    let box_y = (transform.y * canvas_h as f32).round() as i32;
    let box_w = (transform.width * canvas_w as f32).round().max(1.0) as u32;
    let box_h = (transform.height * canvas_h as f32).round().max(1.0) as u32;

    if src_w == 0 || src_h == 0 {
        return (box_x, box_y, box_w, box_h);
    }

    match transform.fit_mode {
        FitMode::Stretch => (box_x, box_y, box_w, box_h),
        FitMode::Contain => {
            let scale = (box_w as f32 / src_w as f32).min(box_h as f32 / src_h as f32);
            let w = (src_w as f32 * scale).round().max(1.0) as u32;
            let h = (src_h as f32 * scale).round().max(1.0) as u32;
            let x = box_x + ((box_w as i32 - w as i32) / 2);
            let y = box_y + ((box_h as i32 - h as i32) / 2);
            (x, y, w, h)
        }
        FitMode::Cover => {
            let scale = (box_w as f32 / src_w as f32).max(box_h as f32 / src_h as f32);
            let w = (src_w as f32 * scale).round().max(1.0) as u32;
            let h = (src_h as f32 * scale).round().max(1.0) as u32;
            let x = box_x + ((box_w as i32 - w as i32) / 2);
            let y = box_y + ((box_h as i32 - h as i32) / 2);
            (x, y, w, h)
        }
    }
}

pub fn blit_source(
    canvas: &mut [u8],
    canvas_w: u32,
    canvas_h: u32,
    src: &RawVideoFrame,
    transform: &SourceTransform,
) {
    if src.width == 0 || src.height == 0 || transform.opacity <= 0.001 {
        return;
    }
    let expected_src_len = src.width as usize * src.height as usize * 4;
    if src.data.len() < expected_src_len {
        return;
    }

    let (dx, dy, dw, dh) = compute_target_rect(canvas_w, canvas_h, src.width, src.height, transform);
    let opacity_u8 = (transform.opacity.clamp(0.0, 1.0) * 255.0).round() as u32;

    // Fast path: exact full-canvas opaque blit.
    if dx == 0
        && dy == 0
        && dw == canvas_w
        && dh == canvas_h
        && src.width == canvas_w
        && src.height == canvas_h
        && opacity_u8 == 255
    {
        // Check if first & center pixels are opaque; if opaque canvas-sized capture, memcpy directly.
        if src.data[3] == 255 && src.data[expected_src_len - 1] == 255 {
            canvas.copy_from_slice(&src.data[..expected_src_len]);
            return;
        }
    }

    // Clip destination rectangle to canvas bounds (or box bounds for Cover).
    let (clip_min_x, clip_min_y, clip_max_x, clip_max_y) = if transform.fit_mode == FitMode::Cover {
        let bx = (transform.x * canvas_w as f32).round() as i32;
        let by = (transform.y * canvas_h as f32).round() as i32;
        let bw = (transform.width * canvas_w as f32).round().max(1.0) as i32;
        let bh = (transform.height * canvas_h as f32).round().max(1.0) as i32;
        (
            bx.max(0),
            by.max(0),
            (bx + bw).min(canvas_w as i32),
            (by + bh).min(canvas_h as i32),
        )
    } else {
        (0, 0, canvas_w as i32, canvas_h as i32)
    };

    let start_x = dx.max(clip_min_x);
    let start_y = dy.max(clip_min_y);
    let end_x = (dx + dw as i32).min(clip_max_x);
    let end_y = (dy + dh as i32).min(clip_max_y);
    if start_x >= end_x || start_y >= end_y {
        return;
    }

    let sw = src.width as usize;
    let sh = src.height as usize;
    let x_step = ((sw as u64) << 16) / dw as u64;
    let y_step = ((sh as u64) << 16) / dh as u64;
    let cw_usize = canvas_w as usize;

    for cy in start_y..end_y {
        let rel_y = (cy - dy) as u64;
        let sy = (((rel_y * y_step) >> 16) as usize).min(sh - 1);
        let src_row_base = sy * sw * 4;
        let dst_row_base = cy as usize * cw_usize * 4;

        for cx in start_x..end_x {
            let rel_x = (cx - dx) as u64;
            let sx = (((rel_x * x_step) >> 16) as usize).min(sw - 1);
            let si = src_row_base + sx * 4;
            let di = dst_row_base + cx as usize * 4;

            let sa = (src.data[si + 3] as u32 * opacity_u8) / 255;
            if sa == 0 {
                continue;
            }
            if sa == 255 {
                canvas[di] = src.data[si];
                canvas[di + 1] = src.data[si + 1];
                canvas[di + 2] = src.data[si + 2];
                canvas[di + 3] = 255;
            } else {
                let inv = 255 - sa;
                canvas[di] = ((src.data[si] as u32 * sa + canvas[di] as u32 * inv) / 255) as u8;
                canvas[di + 1] =
                    ((src.data[si + 1] as u32 * sa + canvas[di + 1] as u32 * inv) / 255) as u8;
                canvas[di + 2] =
                    ((src.data[si + 2] as u32 * sa + canvas[di + 2] as u32 * inv) / 255) as u8;
                canvas[di + 3] = 255;
            }
        }
    }
}

fn blend_frames(
    from: &RawVideoFrame,
    to_buf: &[u8],
    cw: u32,
    ch: u32,
    progress: f32,
    out: &mut [u8],
) {
    let alpha = (progress.clamp(0.0, 1.0) * 255.0).round() as u32;
    let inv = 255 - alpha;
    if from.width == cw && from.height == ch && from.data.len() == to_buf.len() {
        for ((f, t), o) in from
            .data
            .chunks_exact(4)
            .zip(to_buf.chunks_exact(4))
            .zip(out.chunks_exact_mut(4))
        {
            o[0] = ((f[0] as u32 * inv + t[0] as u32 * alpha) / 255) as u8;
            o[1] = ((f[1] as u32 * inv + t[1] as u32 * alpha) / 255) as u8;
            o[2] = ((f[2] as u32 * inv + t[2] as u32 * alpha) / 255) as u8;
            o[3] = 255;
        }
    } else {
        out.copy_from_slice(to_buf);
    }
}

async fn run_screen_capture_producer(
    slot: FrameSlot,
    display_env: String,
    target_id: Option<String>,
    capture_fps: Arc<AtomicU32>,
    stream_fps: Arc<AtomicU32>,
    stream_active: Arc<AtomicBool>,
    recording_active: Arc<AtomicBool>,
    ffmpeg_path: String,
    cancelled: Arc<AtomicBool>,
    notify: Arc<Notify>,
) {
    let targets = list_capture_targets(&display_env);
    let target = target_id
        .as_deref()
        .and_then(|id| targets.iter().find(|t| t.id == id))
        .or_else(|| targets.first())
        .cloned()
        .unwrap_or_else(|| CaptureTarget::whole(display_env.clone(), 1920, 1080));

    let wayland = is_wayland_session();
    let has_cosmic = which("cosmic-screenshot").is_some();

    if wayland && has_cosmic {
        let tmp = std::env::temp_dir().join(format!(
            "pingulive-cosmic-{}-{}",
            std::process::id(),
            now_epoch_ms()
        ));
        let _ = std::fs::create_dir_all(&tmp);
        while !cancelled.load(Ordering::Acquire) {
            let fps = if stream_active.load(Ordering::Relaxed)
                || recording_active.load(Ordering::Relaxed)
            {
                stream_fps.load(Ordering::Relaxed).clamp(1, 30)
            } else {
                capture_fps.load(Ordering::Relaxed).clamp(1, 30)
            };
            let delay = Duration::from_millis((1000 / fps.max(1)) as u64);
            let started = Instant::now();

            match capture_cosmic_once(&tmp, &target).await {
                Ok(frame) => {
                    if let Ok(mut guard) = slot.write() {
                        *guard = Some(frame);
                    }
                    notify.notify_one();
                }
                Err(err) => {
                    tracing::warn!("cosmic-screenshot falló: {err:#}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
            let elapsed = started.elapsed();
            if elapsed < delay {
                tokio::time::sleep(delay - elapsed).await;
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
        return;
    }

    // X11 / XWayland persistent ffmpeg rawvideo x11grab
    let input = format!("{}+{},{}", target.display, target.x, target.y);
    let video_size = format!("{}x{}", target.width, target.height);
    let out_w = target.width.min(1920);
    let out_h = target.height.min(1080);
    let fps = stream_fps.load(Ordering::Relaxed).clamp(1, 60);
    run_ffmpeg_raw_producer(
        slot,
        ffmpeg_path,
        vec![
            "-f".into(),
            "x11grab".into(),
            "-framerate".into(),
            fps.to_string(),
            "-video_size".into(),
            video_size,
            "-i".into(),
            input,
            "-vf".into(),
            format!("scale={out_w}:{out_h}"),
        ],
        out_w,
        out_h,
        cancelled,
        "x11grab",
    )
    .await;
}

async fn capture_cosmic_once(tmp: &std::path::Path, target: &CaptureTarget) -> Result<RawVideoFrame> {
    // Clear stale pngs so we never accidentally read an old file.
    if let Ok(entries) = std::fs::read_dir(tmp) {
        for e in entries.flatten() {
            if e.path().extension().and_then(|s| s.to_str()) == Some("png") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    let mut command = Command::new("cosmic-screenshot");
    command
        .args(["--interactive=false", "--modal=false", "--notify=false", "-s"])
        .arg(tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(8), command.output())
        .await
        .context("cosmic-screenshot superó el tiempo de espera")?
        .context("No se pudo ejecutar cosmic-screenshot")?;
    if !output.status.success() {
        return Err(anyhow!(
            "cosmic-screenshot estado {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let png_path = latest_png(tmp).ok_or_else(|| anyhow!("cosmic-screenshot no generó PNG"))?;
    let png_bytes = tokio::fs::read(&png_path).await?;
    let _ = tokio::fs::remove_file(&png_path).await;

    let target_clone = target.clone();
    tokio::task::spawn_blocking(move || decode_and_crop_png(&png_bytes, &target_clone))
        .await
        .context("Error en decodificación PNG")?
}

fn decode_and_crop_png(png_bytes: &[u8], target: &CaptureTarget) -> Result<RawVideoFrame> {
    let mut img = image::load_from_memory(png_bytes).context("PNG inválido de captura")?;
    if target.id != "whole" && target.width > 0 && target.height > 0 {
        let (iw, ih) = img.dimensions();
        let x = (target.x.max(0) as u32).min(iw.saturating_sub(1));
        let y = (target.y.max(0) as u32).min(ih.saturating_sub(1));
        let w = target.width.min(iw.saturating_sub(x));
        let h = target.height.min(ih.saturating_sub(y));
        if w > 0 && h > 0 && (x > 0 || y > 0 || w < iw || h < ih) {
            img = img.crop_imm(x, y, w, h);
        }
    }
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(RawVideoFrame {
        width,
        height,
        data: Arc::new(rgba.into_raw()),
    })
}

fn latest_png(dir: &std::path::Path) -> Option<PathBuf> {
    let mut latest: Option<(SystemTime, PathBuf)> = None;
    let entries = std::fs::read_dir(dir).ok()?;
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().and_then(|s| s.to_str()) == Some("png") {
            let mtime = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH);
            if latest.as_ref().map(|(t, _)| mtime >= *t).unwrap_or(true) {
                latest = Some((mtime, p));
            }
        }
    }
    latest.map(|(_, p)| p)
}

async fn run_ffmpeg_raw_producer(
    slot: FrameSlot,
    ffmpeg_path: String,
    input_and_filter_args: Vec<String>,
    width: u32,
    height: u32,
    cancelled: Arc<AtomicBool>,
    label: &'static str,
) {
    let frame_bytes = width as usize * height as usize * 4;
    if frame_bytes == 0 {
        return;
    }

    while !cancelled.load(Ordering::Acquire) {
        let mut cmd = Command::new(&ffmpeg_path);
        cmd.args(["-hide_banner", "-loglevel", "error"]);
        cmd.args(&input_and_filter_args);
        cmd.args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let Ok(mut child) = cmd.spawn() else {
            tracing::warn!("No se pudo iniciar ffmpeg para fuente {label}");
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        };

        let Some(mut stdout) = child.stdout.take() else {
            break;
        };
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                use tokio::io::AsyncBufReadExt;
                let mut lines = tokio::io::BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::warn!("ffmpeg-{label}: {line}");
                }
            });
        }

        let mut buf = vec![0u8; frame_bytes];
        loop {
            if cancelled.load(Ordering::Acquire) {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return;
            }
            match stdout.read_exact(&mut buf).await {
                Ok(_) => {
                    let frame = RawVideoFrame {
                        width,
                        height,
                        data: Arc::new(buf.clone()),
                    };
                    if let Ok(mut guard) = slot.write() {
                        *guard = Some(frame);
                    }
                }
                Err(_) => break,
            }
        }
        let _ = child.wait().await;
        if cancelled.load(Ordering::Acquire) {
            return;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

fn load_image_frame(path: &str) -> Result<RawVideoFrame> {
    let img = image::open(path).with_context(|| format!("No se pudo abrir imagen: {path}"))?;
    let (w, h) = img.dimensions();
    let resized = if w > 1920 || h > 1080 {
        img.resize(1920, 1080, FilterType::Triangle)
    } else {
        img
    };
    let rgba = resized.to_rgba8();
    let (rw, rh) = rgba.dimensions();
    Ok(RawVideoFrame {
        width: rw,
        height: rh,
        data: Arc::new(rgba.into_raw()),
    })
}

async fn render_text_frame(
    ffmpeg_path: &str,
    text: &str,
    font_size: u32,
    color: &str,
    bg_color: Option<&str>,
) -> Result<RawVideoFrame> {
    let width = 1280u32;
    let height = 220u32;
    let escaped = text
        .replace('\\', "\\\\")
        .replace(':', "\\:")
        .replace('\'', "\\'")
        .replace('%', "\\%");
    let box_cfg = match bg_color.map(str::trim).filter(|s| !s.is_empty()) {
        Some(bg) => format!(":box=1:boxcolor={bg}@0.75:boxborderw=16"),
        None => String::new(),
    };
    let filter = format!(
        "drawtext=text='{escaped}':fontcolor={color}:fontsize={font_size}:x=(w-text_w)/2:y=(h-text_h)/2{box_cfg}"
    );
    let output = Command::new(ffmpeg_path)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("color=c=black@0.0:s={width}x{height}"),
            "-vf",
            &filter,
            "-frames:v",
            "1",
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .context("Error ejecutando ffmpeg para renderizar texto")?;

    if !output.status.success() {
        return Err(anyhow!(
            "drawtext falló: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let expected = width as usize * height as usize * 4;
    if output.stdout.len() < expected {
        return Err(anyhow!("Frame de texto incompleto"));
    }
    Ok(RawVideoFrame {
        width,
        height,
        data: Arc::new(output.stdout[..expected].to_vec()),
    })
}

fn parse_hex_rgba(hex: &str) -> [u8; 4] {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&clean[0..2], 16),
            u8::from_str_radix(&clean[2..4], 16),
            u8::from_str_radix(&clean[4..6], 16),
        ) {
            return [r, g, b, 255];
        }
    }
    [29, 34, 48, 255]
}

fn generate_solid_color_frame(rgba: [u8; 4]) -> RawVideoFrame {
    let w = 64u32;
    let h = 64u32;
    let mut data = Vec::with_capacity(w as usize * h as usize * 4);
    for _ in 0..(w * h) {
        data.extend_from_slice(&rgba);
    }
    RawVideoFrame {
        width: w,
        height: h,
        data: Arc::new(data),
    }
}

fn generate_test_bars_frame(w: u32, h: u32) -> RawVideoFrame {
    const BARS: [[u8; 4]; 8] = [
        [235, 235, 235, 255],
        [235, 235, 16, 255],
        [16, 235, 235, 255],
        [16, 235, 16, 255],
        [235, 16, 235, 255],
        [235, 16, 16, 255],
        [16, 16, 235, 255],
        [16, 16, 16, 255],
    ];
    let mut data = Vec::with_capacity(w as usize * h as usize * 4);
    for _y in 0..h {
        for x in 0..w {
            let idx = ((x as usize * BARS.len()) / w as usize).min(BARS.len() - 1);
            data.extend_from_slice(&BARS[idx]);
        }
    }
    RawVideoFrame {
        width: w,
        height: h,
        data: Arc::new(data),
    }
}

fn which(cmd: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(cmd);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn is_wayland_session() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|session| session == "wayland")
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ============================================================
// Display / Monitor Target Discovery (COSMIC & X11/xrandr)
// ============================================================

pub fn list_capture_targets(display_env: &str) -> Vec<CaptureTarget> {
    let wayland = std::env::var("XDG_SESSION_TYPE").unwrap_or_default() == "wayland"
        || std::env::var_os("WAYLAND_DISPLAY").is_some();
    let mut targets = if wayland {
        list_cosmic_targets(display_env)
    } else {
        Vec::new()
    };
    if targets.is_empty() {
        targets = list_xrandr_targets(display_env);
    }

    if targets.is_empty() {
        let (width, height) = detect_screen_size(display_env).unwrap_or((1920, 1080));
        return vec![CaptureTarget::whole(display_env.to_string(), width, height)];
    }

    let min_x = targets.iter().map(|t| t.x as i64).min().unwrap_or(0);
    let min_y = targets.iter().map(|t| t.y as i64).min().unwrap_or(0);
    let max_x = targets
        .iter()
        .map(|t| t.x as i64 + t.width as i64)
        .max()
        .unwrap_or(1920);
    let max_y = targets
        .iter()
        .map(|t| t.y as i64 + t.height as i64)
        .max()
        .unwrap_or(1080);

    for target in &mut targets {
        target.x = (target.x as i64 - min_x) as i32;
        target.y = (target.y as i64 - min_y) as i32;
    }

    let width = (max_x - min_x) as u32;
    let height = (max_y - min_y) as u32;
    targets.insert(
        0,
        CaptureTarget {
            id: "whole".to_string(),
            name: format!("Pantalla completa ({}x{})", width, height),
            display: display_env.to_string(),
            geometry: format!("{}x{}", width, height),
            x: 0,
            y: 0,
            width,
            height,
        },
    );
    targets
}

fn list_cosmic_targets(display_env: &str) -> Vec<CaptureTarget> {
    let output = match std::process::Command::new("cosmic-randr").arg("list").output() {
        Ok(output) if output.status.success() => output,
        _ => return Vec::new(),
    };
    parse_cosmic_targets(&String::from_utf8_lossy(&output.stdout), display_env)
}

#[derive(Default)]
struct CosmicOutput {
    id: String,
    model: Option<String>,
    position: Option<(i32, i32)>,
    resolution: Option<(u32, u32)>,
    scale: f64,
    transform: String,
    enabled: bool,
    in_modes: bool,
}

impl CosmicOutput {
    fn new(line: &str) -> Self {
        Self {
            id: line.split_whitespace().next().unwrap_or_default().to_string(),
            enabled: line.contains("(enabled)"),
            scale: 1.0,
            ..Self::default()
        }
    }

    fn into_target(self, display: &str) -> Option<CaptureTarget> {
        if !self.enabled {
            return None;
        }
        let (mut width, mut height) = self.resolution?;
        let (x, y) = self.position?;
        if self.transform.contains("90") || self.transform.contains("270") {
            std::mem::swap(&mut width, &mut height);
        }
        let x = scale_coordinate(x, self.scale)?;
        let y = scale_coordinate(y, self.scale)?;
        let geometry = format!("{}x{}", width, height);
        let model = self.model.filter(|model| !model.is_empty());
        let name = match model {
            Some(model) => format!("{} · {} ({} @ {},{})", self.id, model, geometry, x, y),
            None => format!("{} ({} @ {},{})", self.id, geometry, x, y),
        };
        Some(CaptureTarget {
            id: self.id,
            name,
            display: display.to_string(),
            geometry,
            x,
            y,
            width,
            height,
        })
    }
}

pub fn parse_cosmic_targets(output: &str, display: &str) -> Vec<CaptureTarget> {
    let mut targets = Vec::new();
    let mut current: Option<CosmicOutput> = None;

    for line in output.lines() {
        if !line.starts_with(char::is_whitespace) && !line.trim().is_empty() {
            if let Some(output) = current.take().and_then(|output| output.into_target(display)) {
                targets.push(output);
            }
            current = Some(CosmicOutput::new(line));
            continue;
        }

        let Some(output) = current.as_mut() else {
            continue;
        };
        let line = line.trim();
        if let Some(model) = line.strip_prefix("Model:") {
            output.model = Some(model.trim().to_string());
        } else if let Some(position) = line.strip_prefix("Position:") {
            output.position = parse_position(position.trim());
        } else if let Some(scale) = line.strip_prefix("Scale:") {
            output.scale = scale
                .trim()
                .trim_end_matches('%')
                .parse::<f64>()
                .ok()
                .filter(|scale| scale.is_finite() && *scale > 0.0)
                .map(|scale| scale / 100.0)
                .unwrap_or(1.0);
        } else if let Some(transform) = line.strip_prefix("Transform:") {
            output.transform = transform.trim().to_string();
        } else if line == "Modes:" {
            output.in_modes = true;
        } else if output.in_modes && line.contains("(current)") {
            output.resolution = line.split_whitespace().next().and_then(parse_resolution);
        }
    }

    if let Some(output) = current.and_then(|output| output.into_target(display)) {
        targets.push(output);
    }
    targets
}

fn list_xrandr_targets(display_env: &str) -> Vec<CaptureTarget> {
    let output = match std::process::Command::new("xrandr").arg("--query").output() {
        Ok(output) if output.status.success() => output,
        _ => return Vec::new(),
    };
    let output = String::from_utf8_lossy(&output.stdout);
    output
        .lines()
        .filter(|line| line.contains(" connected"))
        .filter_map(|line| {
            let name = line.split_whitespace().next()?;
            let (width, height, x, y) = line.split_whitespace().find_map(parse_geometry)?;
            Some(CaptureTarget {
                id: name.to_string(),
                name: format!("{} ({}x{} @ {},{})", name, width, height, x, y),
                display: display_env.to_string(),
                geometry: format!("{}x{}", width, height),
                x,
                y,
                width,
                height,
            })
        })
        .collect()
}

fn parse_position(value: &str) -> Option<(i32, i32)> {
    let (x, y) = value.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

fn parse_resolution(value: &str) -> Option<(u32, u32)> {
    let (width, height) = value.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn scale_coordinate(value: i32, scale: f64) -> Option<i32> {
    let scaled = (value as f64 * scale).round();
    (scaled.is_finite() && scaled >= i32::MIN as f64 && scaled <= i32::MAX as f64)
        .then_some(scaled as i32)
}

pub fn parse_geometry(s: &str) -> Option<(u32, u32, i32, i32)> {
    let x_position = s.find(['+', '-'])?;
    let (resolution, positions) = s.split_at(x_position);
    let (width, height) = parse_resolution(resolution)?;
    let y_offset = positions[1..].find(['+', '-'])? + 1;
    let (x, y) = positions.split_at(y_offset);
    Some((width, height, x.parse().ok()?, y.parse().ok()?))
}

fn detect_screen_size(display_env: &str) -> Result<(u32, u32)> {
    if let Ok(out) = std::process::Command::new("xdpyinfo")
        .arg("-display")
        .arg(display_env)
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            for line in s.lines() {
                let line = line.trim();
                if line.starts_with("dimensions:") {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if parts.len() >= 2 {
                        if let Some((w, h)) = parts[1].split_once('x') {
                            return Ok((w.parse()?, h.parse()?));
                        }
                    }
                }
            }
        }
    }
    Err(anyhow!("No se pudo detectar resolución"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cosmic_monitor_modes_and_scaled_positions() {
        let output = "\
DP-1 (enabled)
  Model: LG ULTRAGEAR
  Position: 1920,0
  Scale: 150%
  Transform: normal
  Modes:
    1920x1080 @ 143.998 Hz (current) (preferred)

DP-3 (enabled)
  Model: HP E24q G4
  Position: 0,0
  Scale: 100%
  Transform: normal
  Modes:
    1920x1080 @ 60 Hz (current)

DP-9 (disabled)
  Position: 3840,0
  Scale: 100%
  Transform: normal
  Modes:
    1920x1080 @ 60 Hz (current)
";

        let targets = parse_cosmic_targets(output, ":1");
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].id, "DP-1");
        assert_eq!(
            targets[0].name,
            "DP-1 · LG ULTRAGEAR (1920x1080 @ 2880,0)"
        );
        assert_eq!((targets[0].x, targets[0].y), (2880, 0));
        assert_eq!(targets[1].id, "DP-3");
        assert_eq!(targets[1].display, ":1");
    }

    #[test]
    fn parses_signed_xrandr_monitor_positions() {
        assert_eq!(
            parse_geometry("1920x1080-1920-10"),
            Some((1920, 1080, -1920, -10))
        );
    }

    #[test]
    fn portal_capture_tracks_preview_and_stream_fps() {
        let mut config = AppConfig::default();
        config.encoding.capture_fps = 55;
        config.encoding.fps = 30;
        let compositor = Compositor::new(&config, ":0".to_string());

        assert_eq!(compositor.portal_fps.load(Ordering::Relaxed), 55);
        compositor.set_stream_active(true);
        assert_eq!(compositor.portal_fps.load(Ordering::Relaxed), 30);
        compositor.set_stream_active(false);
        compositor.set_recording_active(true);
        assert_eq!(compositor.portal_fps.load(Ordering::Relaxed), 30);
        compositor.set_recording_active(false);
        assert_eq!(compositor.portal_fps.load(Ordering::Relaxed), 55);
    }

    #[test]
    fn composites_pip_layer_over_background() {
        let mut canvas = vec![0u8; 10 * 10 * 4];
        let bg = generate_solid_color_frame([10, 20, 30, 255]);
        blit_source(&mut canvas, 10, 10, &bg, &SourceTransform::default());
        assert_eq!(&canvas[0..4], &[10, 20, 30, 255]);

        let overlay = generate_solid_color_frame([200, 100, 50, 255]);
        let pip = SourceTransform {
            x: 0.5,
            y: 0.5,
            width: 0.5,
            height: 0.5,
            opacity: 1.0,
            fit_mode: FitMode::Stretch,
        };
        blit_source(&mut canvas, 10, 10, &overlay, &pip);
        // Top-left remains background
        assert_eq!(&canvas[0..4], &[10, 20, 30, 255]);
        // Bottom-right (pixel 7,7) is overlay
        let idx = (7 * 10 + 7) * 4;
        assert_eq!(&canvas[idx..idx + 4], &[200, 100, 50, 255]);
    }
}
