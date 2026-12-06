mod agent_api;
mod audio;
mod browser_source;
mod compositor;
mod config;
mod ffmpeg_proc;
#[cfg(any(target_os = "macos", test))]
mod macos_avfoundation;
mod paths;
mod preview;
mod recording;
mod stream;
#[cfg(target_os = "windows")]
mod wasapi_loopback;
mod window_capture;

use audio::{AudioLevelsSnapshot, AudioMeterManager};
use compositor::{CameraDevice, CaptureTarget, Compositor};
use config::{
    AppConfig, AudioConfig, EncodingConfig, InputConfig, PlatformConfig, SourceSettings,
    SourceTransform, TransitionKind,
};
use ffmpeg_proc::{gpu_capability, GpuCapability};
use recording::{RecordingManager, RecordingSnapshot};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use stream::{platform_statuses, PlatformStatus, StreamManager, StreamSnapshot};
use tauri::{Manager, State};
use tokio::sync::Mutex;

pub struct AppState {
    pub config_path: PathBuf,
    pub config: Arc<Mutex<AppConfig>>,
    pub stream: StreamManager,
    pub recording: RecordingManager,
    pub compositor: Compositor,
    pub audio_meter: AudioMeterManager,
    pub preview_port: u16,
    pub prev_cpu: Arc<std::sync::Mutex<Option<CpuSample>>>,
}

#[derive(Serialize, Clone)]
pub struct SystemStats {
    pub cpu_percent: f64,
}

#[derive(Clone, Copy, Default)]
pub struct CpuSample {
    idle: u64,
    total: u64,
}

#[tauri::command]
async fn get_system_stats(state: State<'_, AppState>) -> Result<SystemStats, String> {
    let curr = read_cpu_sample().map_err(|e| e.to_string())?;
    let mut prev_guard = state
        .prev_cpu
        .lock()
        .map_err(|_| "Error de estado CPU".to_string())?;
    let cpu_percent = match *prev_guard {
        Some(prev) => {
            let idle_delta = curr.idle.saturating_sub(prev.idle);
            let total_delta = curr.total.saturating_sub(prev.total);
            if total_delta == 0 {
                0.0
            } else {
                ((total_delta - idle_delta) as f64 / total_delta as f64) * 100.0
            }
        }
        None => 0.0,
    };
    *prev_guard = Some(curr);
    Ok(SystemStats {
        cpu_percent: cpu_percent.clamp(0.0, 100.0),
    })
}

#[cfg(target_os = "linux")]
fn read_cpu_sample() -> anyhow::Result<CpuSample> {
    let s = std::fs::read_to_string("/proc/stat")?;
    let line = s
        .lines()
        .next()
        .ok_or_else(|| anyhow::anyhow!("no cpu line"))?;
    let parts: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|x| x.parse::<u64>().ok())
        .collect();
    let idle = parts.get(3).copied().unwrap_or(0) + parts.get(4).copied().unwrap_or(0);
    let total: u64 = parts.iter().sum();
    Ok(CpuSample { idle, total })
}

#[cfg(target_os = "windows")]
fn read_cpu_sample() -> anyhow::Result<CpuSample> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetSystemTimes;
    unsafe {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        GetSystemTimes(
            Some(&mut idle as *mut FILETIME),
            Some(&mut kernel as *mut FILETIME),
            Some(&mut user as *mut FILETIME),
        )
        .map_err(|e| anyhow::anyhow!("GetSystemTimes: {e}"))?;
        let ft = |f: &FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        // El tiempo de kernel ya incluye el tiempo idle.
        Ok(CpuSample {
            idle: ft(&idle),
            total: ft(&kernel) + ft(&user),
        })
    }
}

#[cfg(target_os = "macos")]
fn read_cpu_sample() -> anyhow::Result<CpuSample> {
    // kern.cp_time: user nice sys idle (ticks del kernel)
    let output = std::process::Command::new("sysctl")
        .args(["-n", "kern.cp_time"])
        .output()?;
    if !output.status.success() {
        return Err(anyhow::anyhow!("sysctl kern.cp_time falló"));
    }
    let s = String::from_utf8_lossy(&output.stdout);
    let parts: Vec<u64> = s
        .split_whitespace()
        .filter_map(|x| x.parse::<u64>().ok())
        .collect();
    if parts.len() < 4 {
        return Err(anyhow::anyhow!("salida de sysctl inesperada"));
    }
    let idle = parts[3];
    let total: u64 = parts[..4].iter().sum();
    Ok(CpuSample { idle, total })
}

#[derive(Serialize)]
pub struct StatusResponse {
    pub running: bool,
    pub started_at: Option<String>,
    pub last_error: Option<String>,
    pub last_log: Option<String>,
    pub outputs: Vec<String>,
    pub pid: Option<u32>,
    pub platforms: Vec<PlatformStatus>,
    pub recording: RecordingSnapshot,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct PublicPlatform {
    pub name: String,
    pub enabled: bool,
    pub rtmp_url: String,
    pub stream_key: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct PublicConfig {
    pub server_host: String,
    pub server_port: u16,
    pub input: InputConfig,
    pub encoding: EncodingConfig,
    pub audio: AudioConfig,
    pub transition: TransitionKind,
    pub transition_duration_ms: u32,
    pub recordings_dir: String,
    pub twitch: PublicPlatform,
    pub youtube: PublicPlatform,
    pub twitter: PublicPlatform,
}

#[derive(Deserialize)]
pub struct UpdateConfigPayload {
    pub input: Option<InputConfig>,
    pub encoding: Option<EncodingConfig>,
    pub audio: Option<AudioConfig>,
    pub transition: Option<TransitionKind>,
    pub transition_duration_ms: Option<u32>,
    pub recordings_dir: Option<String>,
    pub twitch: Option<PublicPlatform>,
    pub youtube: Option<PublicPlatform>,
    pub twitter: Option<PublicPlatform>,
}

fn to_public(cfg: &AppConfig) -> PublicConfig {
    let map = |p: &PlatformConfig| PublicPlatform {
        name: p.name.clone(),
        enabled: p.enabled,
        rtmp_url: p.rtmp_url.clone(),
        stream_key: p.masked_key(),
    };
    PublicConfig {
        server_host: cfg.server_host.clone(),
        server_port: cfg.server_port,
        input: cfg.input.clone(),
        encoding: cfg.encoding.clone(),
        audio: cfg.audio.clone(),
        transition: cfg.transition,
        transition_duration_ms: cfg.transition_duration_ms,
        recordings_dir: cfg.recordings_dir.clone(),
        twitch: map(&cfg.twitch),
        youtube: map(&cfg.youtube),
        twitter: map(&cfg.twitter),
    }
}

fn apply_platform_update(target: &mut PlatformConfig, incoming: Option<PublicPlatform>) {
    let Some(p) = incoming else { return };
    target.enabled = p.enabled;
    if !p.rtmp_url.trim().is_empty() {
        target.rtmp_url = p.rtmp_url.trim().to_string();
    }
    let key = p.stream_key.trim();
    if !key.is_empty() && !key.starts_with("****") {
        target.stream_key = key.to_string();
    }
}

fn snapshot_to_status(
    snap: StreamSnapshot,
    recording: RecordingSnapshot,
    cfg: &AppConfig,
) -> StatusResponse {
    StatusResponse {
        running: snap.running,
        started_at: snap.started_at.map(|t| t.to_rfc3339()),
        last_error: snap.last_error,
        last_log: snap.last_log,
        outputs: snap.outputs,
        pid: snap.pid,
        platforms: platform_statuses(cfg),
        recording,
    }
}

#[tauri::command]
async fn get_status(state: State<'_, AppState>) -> Result<StatusResponse, String> {
    let snap = state.stream.snapshot().await;
    let rec = state.recording.snapshot().await;
    let cfg = state.config.lock().await;
    Ok(snapshot_to_status(snap, rec, &cfg))
}

#[tauri::command]
async fn start_stream(state: State<'_, AppState>) -> Result<StatusResponse, String> {
    let cfg = state.config.lock().await.clone();
    state.compositor.sync_config(&cfg).await;
    let comp = (cfg.input.kind == "scene").then(|| state.compositor.clone());
    state
        .stream
        .start(&cfg, comp)
        .await
        .map_err(|e| e.to_string())?;
    let snap = state.stream.snapshot().await;
    let rec = state.recording.snapshot().await;
    Ok(snapshot_to_status(snap, rec, &cfg))
}

#[tauri::command]
async fn stop_stream(state: State<'_, AppState>) -> Result<StatusResponse, String> {
    state
        .stream
        .stop(Some(state.compositor.clone()))
        .await
        .map_err(|e| e.to_string())?;
    let snap = state.stream.snapshot().await;
    let rec = state.recording.snapshot().await;
    let cfg = state.config.lock().await;
    Ok(snapshot_to_status(snap, rec, &cfg))
}

#[tauri::command]
async fn start_recording(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<RecordingSnapshot, String> {
    let cfg = state.config.lock().await.clone();
    state.compositor.sync_config(&cfg).await;
    let output_dir = resolve_recordings_dir(&app, &cfg)?;
    let comp = (cfg.input.kind == "scene").then(|| state.compositor.clone());
    state
        .recording
        .start(&cfg, &output_dir, comp)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn stop_recording(state: State<'_, AppState>) -> Result<RecordingSnapshot, String> {
    state
        .recording
        .stop(Some(state.compositor.clone()))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_recording_status(state: State<'_, AppState>) -> Result<RecordingSnapshot, String> {
    Ok(state.recording.snapshot().await)
}

#[tauri::command]
async fn open_recordings_folder(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let output_dir = {
        let cfg = state.config.lock().await;
        resolve_recordings_dir(&app, &cfg)?
    };
    std::fs::create_dir_all(&output_dir).map_err(|e| e.to_string())?;
    open_path_in_file_manager(&output_dir)
}

#[tauri::command]
async fn choose_recordings_folder(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    let current = {
        let cfg = state.config.lock().await;
        resolve_recordings_dir(&app, &cfg)?
    };
    let Some(picked) = pick_directory(&dialog_start_dir(&current)).await? else {
        return Ok(None);
    };
    if !picked.is_dir() {
        return Err("La ruta elegida no es una carpeta.".to_string());
    }
    let picked = picked.canonicalize().unwrap_or(picked);
    ensure_dir_writable(&picked)?;
    let display = picked.display().to_string();
    let mut cfg = state.config.lock().await;
    cfg.recordings_dir = display.clone();
    cfg.save(&state.config_path).map_err(|e| e.to_string())?;
    Ok(Some(display))
}

fn resolve_recordings_dir(app: &tauri::AppHandle, cfg: &AppConfig) -> Result<PathBuf, String> {
    let custom = cfg.recordings_dir.trim();
    if !custom.is_empty() {
        return Ok(PathBuf::from(custom));
    }
    Ok(app
        .path()
        .video_dir()
        .map_err(|e| format!("No se encontró la carpeta de vídeos: {e}"))?
        .join("Pingulive"))
}

fn dialog_start_dir(path: &std::path::Path) -> PathBuf {
    let mut cursor = path.to_path_buf();
    loop {
        if cursor.is_dir() {
            return cursor;
        }
        if !cursor.pop() {
            return PathBuf::from(".");
        }
    }
}

fn ensure_dir_writable(dir: &std::path::Path) -> Result<(), String> {
    let probe = dir.join(".pingulive-write-test");
    std::fs::write(&probe, b"").map_err(|e| {
        format!(
            "No se puede escribir en {}: {e}",
            dir.display()
        )
    })?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

#[cfg(target_os = "linux")]
async fn pick_directory(initial: &std::path::Path) -> Result<Option<PathBuf>, String> {
    use ashpd::desktop::file_chooser::SelectedFiles;
    use ashpd::desktop::ResponseError;

    let request = SelectedFiles::open_file()
        .title("Carpeta de grabaciones")
        .accept_label("Seleccionar")
        .modal(true)
        .directory(true)
        .current_folder::<&std::path::Path>(Some(initial))
        .map_err(|e| format!("No se pudo preparar el selector de carpetas: {e}"))?
        .send()
        .await
        .map_err(|e| {
            if is_folder_dialog_cancelled(&e) {
                String::new()
            } else {
                format!("No se pudo abrir el selector de carpetas: {e}")
            }
        });
    let request = match request {
        Ok(request) => request,
        Err(message) if message.is_empty() => return Ok(None),
        Err(message) => return Err(message),
    };
    let files = request.response().map_err(|e| {
        if matches!(e, ashpd::Error::Response(ResponseError::Cancelled)) {
            String::new()
        } else {
            format!("No se pudo elegir la carpeta: {e}")
        }
    });
    let files = match files {
        Ok(files) => files,
        Err(message) if message.is_empty() => return Ok(None),
        Err(message) => return Err(message),
    };
    let Some(uri) = files.uris().first() else {
        return Ok(None);
    };
    uri_to_path(uri.as_str()).map(Some)
}

#[cfg(target_os = "linux")]
fn is_folder_dialog_cancelled(err: &ashpd::Error) -> bool {
    use ashpd::desktop::ResponseError;
    matches!(
        err,
        ashpd::Error::Response(ResponseError::Cancelled)
            | ashpd::Error::Portal(ashpd::PortalError::Cancelled(_))
    )
}

#[cfg(not(target_os = "linux"))]
async fn pick_directory(initial: &std::path::Path) -> Result<Option<PathBuf>, String> {
    let initial = initial.to_path_buf();
    tokio::task::spawn_blocking(move || {
        rfd::FileDialog::new()
            .set_title("Carpeta de grabaciones")
            .set_directory(&initial)
            .pick_folder()
    })
    .await
    .map_err(|e| format!("No se pudo abrir el selector de carpetas: {e}"))
}

#[cfg(target_os = "linux")]
fn uri_to_path(uri: &str) -> Result<PathBuf, String> {
    let rest = uri
        .strip_prefix("file://")
        .ok_or_else(|| format!("URI de carpeta no reconocida: {uri}"))?;
    let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
    let decoded = percent_decode(path_part)?;
    if decoded.is_empty() {
        return Err(format!("URI de carpeta no reconocida: {uri}"));
    }
    // file:///C:/Users queda como /C:/Users.
    if let Some(windows) = decoded.strip_prefix('/') {
        if windows.len() >= 3 && windows.as_bytes()[1] == b':' {
            return Ok(PathBuf::from(windows));
        }
    }
    Ok(PathBuf::from(decoded))
}

#[cfg(target_os = "linux")]
fn percent_decode(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).map_err(|_| "La ruta elegida no es UTF-8".to_string())
}

#[cfg(target_os = "linux")]
fn open_path_in_file_manager(path: &std::path::Path) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map_err(|e| format!("No se pudo abrir el gestor de archivos: {e}"))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn open_path_in_file_manager(path: &std::path::Path) -> Result<(), String> {
    std::process::Command::new("explorer")
        .arg(path)
        .spawn()
        .map_err(|e| format!("No se pudo abrir el Explorador: {e}"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn open_path_in_file_manager(path: &std::path::Path) -> Result<(), String> {
    std::process::Command::new("open")
        .arg(path)
        .spawn()
        .map_err(|e| format!("No se pudo abrir Finder: {e}"))?;
    Ok(())
}

#[tauri::command]
async fn get_config(state: State<'_, AppState>) -> Result<PublicConfig, String> {
    let cfg = state.config.lock().await;
    Ok(to_public(&cfg))
}

#[tauri::command]
async fn update_config(
    state: State<'_, AppState>,
    payload: UpdateConfigPayload,
) -> Result<PublicConfig, String> {
    let updated_cfg = {
        let mut cfg = state.config.lock().await;
        if let Some(enc) = &payload.encoding {
            if !(1..=60).contains(&enc.capture_fps) {
                return Err("Los FPS de captura deben estar entre 1 y 60".to_string());
            }
            if !(1..=60).contains(&enc.fps) {
                return Err("Los FPS de salida deben estar entre 1 y 60".to_string());
            }
        }
        if let Some(input) = payload.input {
            cfg.input = input;
        }
        if let Some(enc) = payload.encoding {
            cfg.encoding = enc;
        }
        if let Some(audio) = payload.audio {
            cfg.audio = audio;
        }
        if let Some(tr) = payload.transition {
            cfg.transition = tr;
        }
        if let Some(ms) = payload.transition_duration_ms {
            cfg.transition_duration_ms = ms.clamp(50, 2000);
        }
        if let Some(dir) = payload.recordings_dir {
            let dir = dir.trim().to_string();
            if !dir.is_empty() && !PathBuf::from(&dir).is_absolute() {
                return Err("La carpeta de grabaciones debe ser una ruta absoluta.".to_string());
            }
            cfg.recordings_dir = dir;
        }
        apply_platform_update(&mut cfg.twitch, payload.twitch);
        apply_platform_update(&mut cfg.youtube, payload.youtube);
        apply_platform_update(&mut cfg.twitter, payload.twitter);
        cfg.save(&state.config_path).map_err(|e| e.to_string())?;
        cfg.clone()
    };
    state.compositor.sync_config(&updated_cfg).await;
    state
        .audio_meter
        .sync(&updated_cfg.audio, &updated_cfg.encoding.ffmpeg_path)
        .await;
    Ok(to_public(&updated_cfg))
}

#[tauri::command]
async fn update_audio(
    state: State<'_, AppState>,
    audio: AudioConfig,
) -> Result<PublicConfig, String> {
    let public = {
        let mut cfg = state.config.lock().await;
        cfg.audio = audio.clone();
        cfg.save(&state.config_path).map_err(|e| e.to_string())?;
        to_public(&cfg)
    };
    let ffmpeg_path = {
        let cfg = state.config.lock().await;
        cfg.encoding.ffmpeg_path.clone()
    };
    state.audio_meter.sync(&audio, &ffmpeg_path).await;
    Ok(public)
}

#[tauri::command]
async fn get_audio_levels(state: State<'_, AppState>) -> Result<AudioLevelsSnapshot, String> {
    Ok(state.audio_meter.snapshot())
}

#[tauri::command]
async fn toggle_platform(state: State<'_, AppState>, name: String) -> Result<PublicConfig, String> {
    let mut cfg = state.config.lock().await;
    let p = cfg
        .platform_by_key_mut(&name)
        .ok_or_else(|| "Plataforma no encontrada".to_string())?;
    p.enabled = !p.enabled;
    cfg.save(&state.config_path).map_err(|e| e.to_string())?;
    Ok(to_public(&cfg))
}

#[derive(Serialize, Clone)]
pub struct ScenesResponse {
    pub active_scene_id: String,
    pub active_source_id: Option<String>,
    pub scenes: Vec<config::Scene>,
    pub portal_active_sources: Vec<String>,
    pub transition: TransitionKind,
    pub transition_duration_ms: u32,
}

fn scenes_response(cfg: &AppConfig, compositor: &Compositor) -> ScenesResponse {
    ScenesResponse {
        active_scene_id: cfg.active_scene_id.clone(),
        active_source_id: cfg.active_source_id.clone(),
        scenes: cfg.scenes.clone(),
        portal_active_sources: compositor.active_portal_sources(),
        transition: cfg.transition,
        transition_duration_ms: cfg.transition_duration_ms,
    }
}

#[tauri::command]
async fn get_scenes(state: State<'_, AppState>) -> Result<ScenesResponse, String> {
    let mut cfg = state.config.lock().await;
    cfg.ensure_scenes();
    Ok(scenes_response(&cfg, &state.compositor))
}

#[derive(Deserialize)]
pub struct AddScenePayload {
    pub name: String,
}

#[tauri::command]
async fn add_scene(
    state: State<'_, AppState>,
    payload: AddScenePayload,
) -> Result<ScenesResponse, String> {
    let cfg_clone = {
        let mut cfg = state.config.lock().await;
        let name = payload.name.trim();
        let name = if name.is_empty() {
            format!("Escena {}", cfg.scenes.len() + 1)
        } else {
            name.to_string()
        };
        cfg.add_scene(name);
        cfg.save(&state.config_path).map_err(|e| e.to_string())?;
        cfg.clone()
    };
    state.compositor.sync_config(&cfg_clone).await;
    Ok(scenes_response(&cfg_clone, &state.compositor))
}

#[derive(Deserialize)]
pub struct RenameScenePayload {
    pub scene_id: String,
    pub name: String,
}

#[tauri::command]
async fn rename_scene(
    state: State<'_, AppState>,
    payload: RenameScenePayload,
) -> Result<ScenesResponse, String> {
    let mut cfg = state.config.lock().await;
    if !cfg.rename_scene(&payload.scene_id, payload.name) {
        return Err("No se pudo renombrar la escena".to_string());
    }
    cfg.save(&state.config_path).map_err(|e| e.to_string())?;
    Ok(scenes_response(&cfg, &state.compositor))
}

#[derive(Deserialize)]
pub struct SceneIdPayload {
    pub scene_id: String,
}

#[tauri::command]
async fn remove_scene(
    state: State<'_, AppState>,
    payload: SceneIdPayload,
) -> Result<ScenesResponse, String> {
    let cfg_clone = {
        let mut cfg = state.config.lock().await;
        if !cfg.remove_scene(&payload.scene_id) {
            return Err("No se pudo eliminar la escena (debe existir al menos una)".to_string());
        }
        cfg.save(&state.config_path).map_err(|e| e.to_string())?;
        cfg.clone()
    };
    state.compositor.sync_config(&cfg_clone).await;
    Ok(scenes_response(&cfg_clone, &state.compositor))
}

#[tauri::command]
async fn set_active_scene(
    state: State<'_, AppState>,
    payload: SceneIdPayload,
) -> Result<ScenesResponse, String> {
    let cfg_clone = {
        let mut cfg = state.config.lock().await;
        if !cfg.set_active_scene(&payload.scene_id) {
            return Err("Escena no encontrada".to_string());
        }
        cfg.save(&state.config_path).map_err(|e| e.to_string())?;
        cfg.clone()
    };
    state.compositor.sync_config(&cfg_clone).await;
    Ok(scenes_response(&cfg_clone, &state.compositor))
}

#[derive(Deserialize)]
pub struct AddSourcePayload {
    pub scene_id: String,
    pub name: String,
    pub kind: String,
    pub transform: Option<SourceTransform>,
    pub settings: Option<SourceSettings>,
}

#[tauri::command]
async fn add_source(
    state: State<'_, AppState>,
    payload: AddSourcePayload,
) -> Result<ScenesResponse, String> {
    let cfg_clone = {
        let mut cfg = state.config.lock().await;
        let kind = if payload.kind.trim().is_empty() {
            "screen_capture".to_string()
        } else {
            payload.kind.trim().to_string()
        };
        let name = if payload.name.trim().is_empty() {
            match kind.as_str() {
                "window_capture" => "Captura de ventana".to_string(),
                "camera" => "Cámara web".to_string(),
                "image" => "Imagen / Logo".to_string(),
                "media" => "Vídeo / Media".to_string(),
                "text" => "Texto".to_string(),
                "color" => "Fondo / Color".to_string(),
                "browser" => "Navegador / Web".to_string(),
                _ => "Captura de pantalla".to_string(),
            }
        } else {
            payload.name.trim().to_string()
        };
        cfg.add_source_to_scene(
            &payload.scene_id,
            name,
            kind,
            payload.transform,
            payload.settings,
        )
        .ok_or_else(|| "Escena no encontrada".to_string())?;
        cfg.save(&state.config_path).map_err(|e| e.to_string())?;
        cfg.clone()
    };
    state.compositor.sync_config(&cfg_clone).await;
    Ok(scenes_response(&cfg_clone, &state.compositor))
}

#[derive(Deserialize)]
pub struct UpdateSourcePayload {
    pub scene_id: String,
    pub source_id: String,
    pub name: Option<String>,
    pub transform: Option<SourceTransform>,
    pub settings: Option<SourceSettings>,
}

#[tauri::command]
async fn update_source(
    state: State<'_, AppState>,
    payload: UpdateSourcePayload,
) -> Result<ScenesResponse, String> {
    let cfg_clone = {
        let mut cfg = state.config.lock().await;
        if !cfg.update_source(
            &payload.scene_id,
            &payload.source_id,
            payload.name,
            payload.transform,
            payload.settings,
        ) {
            return Err("Fuente no encontrada".to_string());
        }
        cfg.save(&state.config_path).map_err(|e| e.to_string())?;
        cfg.clone()
    };
    state.compositor.sync_config(&cfg_clone).await;
    Ok(scenes_response(&cfg_clone, &state.compositor))
}

#[derive(Deserialize)]
pub struct PreviewSourceTransformPayload {
    pub scene_id: String,
    pub source_id: String,
    pub transform: SourceTransform,
}

#[tauri::command]
async fn preview_source_transform(
    state: State<'_, AppState>,
    payload: PreviewSourceTransformPayload,
) -> Result<(), String> {
    let transform = payload.transform.clamped();
    if !state.compositor.update_source_transform(
        &payload.scene_id,
        &payload.source_id,
        &transform,
    ) {
        return Err("La fuente no pertenece a la escena activa".to_string());
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct MoveSourcePayload {
    pub scene_id: String,
    pub source_id: String,
    pub delta: i32,
}

#[tauri::command]
async fn move_source(
    state: State<'_, AppState>,
    payload: MoveSourcePayload,
) -> Result<ScenesResponse, String> {
    let cfg_clone = {
        let mut cfg = state.config.lock().await;
        if !cfg.move_source(&payload.scene_id, &payload.source_id, payload.delta) {
            return Err("No se pudo mover la fuente".to_string());
        }
        cfg.save(&state.config_path).map_err(|e| e.to_string())?;
        cfg.clone()
    };
    state.compositor.sync_config(&cfg_clone).await;
    Ok(scenes_response(&cfg_clone, &state.compositor))
}

#[derive(Deserialize)]
pub struct SourceIdPayload {
    pub scene_id: String,
    pub source_id: String,
}

#[tauri::command]
async fn remove_source(
    state: State<'_, AppState>,
    payload: SourceIdPayload,
) -> Result<ScenesResponse, String> {
    let cfg_clone = {
        let mut cfg = state.config.lock().await;
        if !cfg.remove_source(&payload.scene_id, &payload.source_id) {
            return Err("Fuente no encontrada".to_string());
        }
        cfg.save(&state.config_path).map_err(|e| e.to_string())?;
        cfg.clone()
    };
    state.compositor.sync_config(&cfg_clone).await;
    Ok(scenes_response(&cfg_clone, &state.compositor))
}

#[tauri::command]
async fn toggle_source(
    state: State<'_, AppState>,
    payload: SourceIdPayload,
) -> Result<ScenesResponse, String> {
    let cfg_clone = {
        let mut cfg = state.config.lock().await;
        if !cfg.toggle_source(&payload.scene_id, &payload.source_id) {
            return Err("Fuente no encontrada".to_string());
        }
        cfg.save(&state.config_path).map_err(|e| e.to_string())?;
        cfg.clone()
    };
    state.compositor.sync_config(&cfg_clone).await;
    Ok(scenes_response(&cfg_clone, &state.compositor))
}

#[tauri::command]
async fn set_active_source(
    state: State<'_, AppState>,
    payload: SourceIdPayload,
) -> Result<ScenesResponse, String> {
    let mut cfg = state.config.lock().await;
    if cfg.active_scene_id != payload.scene_id || !cfg.set_active_source(&payload.source_id) {
        return Err("Fuente activa no válida".to_string());
    }
    cfg.save(&state.config_path).map_err(|e| e.to_string())?;
    Ok(scenes_response(&cfg, &state.compositor))
}

#[tauri::command]
async fn list_capture_targets(state: State<'_, AppState>) -> Result<Vec<CaptureTarget>, String> {
    let (display_name, ffmpeg_path) = {
        let cfg = state.config.lock().await;
        (
            std::env::var("DISPLAY").unwrap_or_else(|_| ":0.0".to_string()),
            cfg.encoding.ffmpeg_path.clone(),
        )
    };
    Ok(compositor::list_capture_targets(&display_name, &ffmpeg_path))
}

#[tauri::command]
async fn list_cameras(state: State<'_, AppState>) -> Result<Vec<CameraDevice>, String> {
    let ffmpeg_path = {
        let cfg = state.config.lock().await;
        cfg.encoding.ffmpeg_path.clone()
    };
    Ok(compositor::list_camera_devices(&ffmpeg_path))
}

#[tauri::command]
async fn list_audio_devices(state: State<'_, AppState>) -> Result<Vec<audio::AudioDevice>, String> {
    let ffmpeg_path = {
        let cfg = state.config.lock().await;
        cfg.encoding.ffmpeg_path.clone()
    };
    Ok(audio::list_audio_devices(&ffmpeg_path))
}

#[tauri::command]
async fn get_window_picker() -> Result<window_capture::WindowPickerInfo, String> {
    Ok(window_capture::window_picker_info())
}

#[tauri::command]
async fn get_gpu_capability(state: State<'_, AppState>) -> Result<GpuCapability, String> {
    let ffmpeg_path = {
        let cfg = state.config.lock().await;
        cfg.encoding.ffmpeg_path.clone()
    };
    Ok(gpu_capability(&ffmpeg_path).await)
}

#[derive(Deserialize)]
pub struct SetCaptureTargetPayload {
    pub target_id: String,
    pub scene_id: String,
    pub source_id: String,
}

#[tauri::command]
async fn set_capture_target(
    state: State<'_, AppState>,
    payload: SetCaptureTargetPayload,
) -> Result<CaptureTarget, String> {
    let (display_name, ffmpeg_path) = {
        let cfg = state.config.lock().await;
        (
            std::env::var("DISPLAY").unwrap_or_else(|_| ":0.0".to_string()),
            cfg.encoding.ffmpeg_path.clone(),
        )
    };
    let targets = compositor::list_capture_targets(&display_name, &ffmpeg_path);
    let target = targets
        .into_iter()
        .find(|t| t.id == payload.target_id)
        .ok_or_else(|| "Objetivo de captura no encontrado".to_string())?;
    let (cfg_clone, wayland) = {
        let mut cfg = state.config.lock().await;
        if cfg.active_scene_id != payload.scene_id {
            return Err("La escena de la fuente ya no está activa".to_string());
        }
        let source = cfg
            .scenes
            .iter_mut()
            .find(|scene| scene.id == payload.scene_id)
            .and_then(|scene| {
                scene
                    .sources
                    .iter_mut()
                    .find(|source| source.id == payload.source_id)
            })
            .filter(|source| source.enabled && source.kind == "screen_capture")
            .ok_or_else(|| "Fuente de captura no encontrada".to_string())?;
        let target_changed = source.settings.display.as_deref() != Some(target.id.as_str());
        source.settings.display = Some(target.id.clone());
        source.transform = SourceTransform::default();
        if target_changed {
            source.settings.restore_token = None;
        }
        cfg.active_source_id = Some(payload.source_id.clone());
        cfg.save(&state.config_path).map_err(|e| e.to_string())?;
        let wayland = std::env::var("XDG_SESSION_TYPE").is_ok_and(|session| session == "wayland")
            || std::env::var_os("WAYLAND_DISPLAY").is_some();
        (cfg.clone(), wayland)
    };
    if wayland {
        let source_payload = SourceIdPayload {
            scene_id: payload.scene_id,
            source_id: payload.source_id,
        };
        if let Err(error) = start_portal_source(&state, &source_payload, "screen_capture").await {
            state.compositor.sync_config(&cfg_clone).await;
            return Err(format!(
                "No se pudo iniciar la captura fluida de PipeWire; se usa la captura COSMIC de respaldo: {error}"
            ));
        }
    } else {
        state.compositor.sync_config(&cfg_clone).await;
    }
    Ok(target)
}

#[tauri::command]
async fn select_window_capture(
    state: State<'_, AppState>,
    payload: SourceIdPayload,
) -> Result<ScenesResponse, String> {
    start_portal_source(&state, &payload, "window_capture").await
}

#[tauri::command]
async fn select_portal_screen_capture(
    state: State<'_, AppState>,
    payload: SourceIdPayload,
) -> Result<ScenesResponse, String> {
    start_portal_source(&state, &payload, "screen_capture").await
}

async fn start_portal_source(
    state: &State<'_, AppState>,
    payload: &SourceIdPayload,
    expected_kind: &str,
) -> Result<ScenesResponse, String> {
    let (source, canvas_size) = {
        let mut cfg = state.config.lock().await;
        if cfg.active_scene_id != payload.scene_id {
            return Err("La escena de la fuente ya no está activa".to_string());
        }
        let source = cfg
            .scenes
            .iter()
            .find(|scene| scene.id == payload.scene_id)
            .and_then(|scene| {
                scene
                    .sources
                    .iter()
                    .find(|source| source.id == payload.source_id)
            })
            .filter(|source| source.enabled && source.kind == expected_kind)
            .cloned()
            .ok_or_else(|| "Fuente no encontrada o desactivada".to_string())?;
        cfg.active_source_id = Some(source.id.clone());
        let canvas_size = cfg.encoding.parsed_resolution();
        (source, canvas_size)
    };

    let new_token = state
        .compositor
        .start_portal_for_source(&source, canvas_size)
        .await
        .map_err(|e| e.to_string())?;

    let mut cfg = state.config.lock().await;
    if let Some(src) = cfg
        .scenes
        .iter_mut()
        .find(|s| s.id == payload.scene_id)
        .and_then(|s| s.sources.iter_mut().find(|src| src.id == payload.source_id))
    {
        src.settings.restore_token = new_token;
    }
    cfg.save(&state.config_path).map_err(|e| e.to_string())?;
    Ok(scenes_response(&cfg, &state.compositor))
}

#[tauri::command]
async fn get_preview_port(state: State<'_, AppState>) -> Result<u16, String> {
    Ok(state.preview_port)
}

#[tauri::command]
async fn get_preview_frame(state: State<'_, AppState>) -> Result<String, String> {
    let (_, frame) = state
        .compositor
        .latest_jpeg()
        .ok_or_else(|| "no frame".to_string())?;
    if frame.is_empty() {
        return Err("no frame".to_string());
    }
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    Ok(STANDARD.encode(&frame))
}

#[derive(Serialize)]
struct AgentApiInfo {
    enabled: bool,
    endpoint: String,
    token: String,
}

fn agent_api_info(enabled: bool, endpoint: String, token: &str) -> AgentApiInfo {
    AgentApiInfo {
        enabled,
        endpoint,
        token: if enabled {
            token.to_string()
        } else {
            String::new()
        },
    }
}

#[tauri::command]
async fn get_agent_api_info(state: State<'_, AppState>) -> Result<AgentApiInfo, String> {
    let cfg = state.config.lock().await;
    Ok(agent_api_info(
        cfg.agent_api_enabled,
        format!("http://127.0.0.1:{}/mcp", state.preview_port),
        &cfg.agent_api_token,
    ))
}

#[tauri::command]
async fn set_agent_api_enabled(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<AgentApiInfo, String> {
    let mut cfg = state.config.lock().await;
    if enabled && cfg.agent_api_token.is_empty() {
        cfg.agent_api_token = agent_api::generate_token()?;
    }
    cfg.agent_api_enabled = enabled;
    cfg.save(&state.config_path)
        .map_err(|error| error.to_string())?;
    Ok(agent_api_info(
        cfg.agent_api_enabled,
        format!("http://127.0.0.1:{}/mcp", state.preview_port),
        &cfg.agent_api_token,
    ))
}

#[tauri::command]
async fn rotate_agent_api_token(state: State<'_, AppState>) -> Result<AgentApiInfo, String> {
    let mut cfg = state.config.lock().await;
    if !cfg.agent_api_enabled {
        return Err("Activa primero la API MCP para cambiar su token.".to_string());
    }
    cfg.agent_api_token = agent_api::generate_token()?;
    cfg.save(&state.config_path)
        .map_err(|error| error.to_string())?;
    Ok(agent_api_info(
        true,
        format!("http://127.0.0.1:{}/mcp", state.preview_port),
        &cfg.agent_api_token,
    ))
}

#[tauri::command]
async fn complete_agent_invocation(
    bridge: State<'_, agent_api::AgentBridge>,
    id: String,
    result: Option<Value>,
    error: Option<String>,
) -> Result<(), String> {
    bridge.complete_invocation(&id, result, error).await
}

#[tauri::command]
async fn resolve_agent_confirmation(
    bridge: State<'_, agent_api::AgentBridge>,
    id: String,
    approved: bool,
) -> Result<(), String> {
    bridge.resolve_confirmation(&id, approved).await
}

#[allow(dead_code)]
fn preferred_capture_target(cfg: &AppConfig, targets: &[CaptureTarget]) -> Option<CaptureTarget> {
    let preferred_id = cfg
        .active_capture_source()
        .filter(|source| source.kind == "screen_capture")
        .and_then(|source| source.settings.display.as_deref());
    preferred_id
        .and_then(|id| targets.iter().find(|target| target.id == id))
        .or_else(|| targets.first())
        .cloned()
}

fn load_or_default(path: &PathBuf) -> AppConfig {
    let mut cfg = if path.exists() {
        AppConfig::load(path).unwrap_or_default()
    } else {
        let cfg = AppConfig::default();
        let _ = cfg.save(path);
        cfg
    };
    cfg.ensure_scenes();
    cfg
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,pingulive=debug")),
        )
        .with_target(false)
        .init();

    #[cfg(target_os = "macos")]
    configure_macos_path();

    let config_path = AppConfig::default_path();
    let cfg = load_or_default(&config_path);
    let display_name = std::env::var("DISPLAY").unwrap_or_else(|_| ":0.0".to_string());

    let (listener, preview_port) =
        preview::bind_preview_listener(8787).expect("No se pudo abrir servidor local de preview");

    let compositor = Compositor::new(&cfg, display_name);
    let audio_meter = AudioMeterManager::new();
    let initial_cfg = cfg.clone();

    let state = AppState {
        config_path,
        config: Arc::new(Mutex::new(cfg)),
        stream: StreamManager::new(),
        recording: RecordingManager::new(),
        compositor: compositor.clone(),
        audio_meter: audio_meter.clone(),
        preview_port,
        prev_cpu: Arc::new(std::sync::Mutex::new(None)),
    };

    let agent_bridge = agent_api::AgentBridge::default();
    let comp_for_server = compositor.clone();
    let comp_for_loop = compositor.clone();
    let meter_for_setup = audio_meter.clone();

    tauri::Builder::default()
        .manage(state)
        .manage(agent_bridge.clone())
        .invoke_handler(tauri::generate_handler![
            get_status,
            start_stream,
            stop_stream,
            start_recording,
            stop_recording,
            get_recording_status,
            open_recordings_folder,
            choose_recordings_folder,
            get_config,
            update_config,
            update_audio,
            get_audio_levels,
            toggle_platform,
            get_scenes,
            add_scene,
            rename_scene,
            remove_scene,
            set_active_scene,
            add_source,
            update_source,
            preview_source_transform,
            move_source,
            remove_source,
            toggle_source,
            set_active_source,
            list_capture_targets,
            list_cameras,
            list_audio_devices,
            get_window_picker,
            get_gpu_capability,
            set_capture_target,
            select_window_capture,
            select_portal_screen_capture,
            get_preview_port,
            get_preview_frame,
            get_system_stats,
            get_agent_api_info,
            set_agent_api_enabled,
            rotate_agent_api_token,
            complete_agent_invocation,
            resolve_agent_confirmation
        ])
        .setup(move |app| {
            let app_state = app.state::<AppState>();
            let agent_api_state = agent_api::AgentApiState::new(
                app.handle().clone(),
                app_state.config.clone(),
                agent_bridge.clone(),
            );
            tauri::async_runtime::spawn(async move {
                if let Err(e) =
                    preview::serve_preview(comp_for_server, agent_api_state, listener).await
                {
                    tracing::error!("Preview server error: {}", e);
                }
            });
            tauri::async_runtime::spawn(async move {
                meter_for_setup
                    .sync(&initial_cfg.audio, &initial_cfg.encoding.ffmpeg_path)
                    .await;
                comp_for_loop.sync_config(&initial_cfg).await;
                comp_for_loop.run_loop().await;
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error al iniciar Pingulive Studio");
}

#[cfg(target_os = "macos")]
fn configure_macos_path() {
    let mut paths: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    let mut changed = false;
    for candidate in ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"] {
        let path = PathBuf::from(candidate);
        if path.is_dir() && !paths.contains(&path) {
            paths.push(path);
            changed = true;
        }
    }
    if !changed {
        return;
    }
    match std::env::join_paths(paths) {
        Ok(path) => std::env::set_var("PATH", path),
        Err(error) => tracing::warn!("No se pudo ampliar PATH para Homebrew/macOS: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_saved_monitor_for_active_scene() {
        let mut config = AppConfig::default();
        config.scenes[0].sources[0].settings.display = Some("DP-3".to_string());
        let targets = vec![
            CaptureTarget {
                id: "DP-1".to_string(),
                name: "Monitor 1".to_string(),
                display: ":0".to_string(),
                geometry: "1920x1080".to_string(),
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            CaptureTarget {
                id: "DP-3".to_string(),
                name: "Monitor 2".to_string(),
                display: ":0".to_string(),
                geometry: "1920x1080".to_string(),
                x: 1920,
                y: 0,
                width: 1920,
                height: 1080,
            },
        ];

        assert_eq!(
            preferred_capture_target(&config, &targets).map(|target| target.id),
            Some("DP-3".to_string())
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn decodes_folder_file_uri() {
        let path = uri_to_path("file:///home/mario/V%C3%ADdeos/Pingulive").unwrap();
        assert_eq!(path, PathBuf::from("/home/mario/Vídeos/Pingulive"));
        let windows = uri_to_path("file:///C:/Users/mario/Videos").unwrap();
        assert_eq!(windows, PathBuf::from("C:/Users/mario/Videos"));
    }
}
