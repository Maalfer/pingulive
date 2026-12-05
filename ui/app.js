const $ = (id) => document.getElementById(id);

let lastConfig = null;
let scenesState = {
  active_scene_id: null,
  active_source_id: null,
  scenes: [],
  portal_active_sources: [],
  transition: 'fade',
  transition_duration_ms: 250,
};
let selectedSceneId = null;
let selectedSourceId = null;
let captureTargets = [];
let cameraDevices = [];
let audioDevices = [];
let windowPicker = { mode: 'portal', windows: [] };
let previewPort = 8787;
let previewWanted = true;
let streamRunning = false;
let streamStartedAt = null;
let previewStageRect = null;
let workspacePreviewAvailable = false;
let gizmoDragActive = false;
let activeModal = null;
let modalReturnFocus = null;
let contextMenuReturnFocus = null;
let contextMenuAnchor = null;

function getTauriInvoke() {
  if (window.__TAURI__?.core?.invoke) return window.__TAURI__.core.invoke;
  if (window.__TAURI__?.invoke) return window.__TAURI__.invoke;
  if (window.__TAURI_INTERNALS__?.invoke) return window.__TAURI_INTERNALS__.invoke;
  return null;
}

const tauriInvoke = getTauriInvoke();
const hasTauri = !!tauriInvoke;

async function invokeCmd(cmd, args = {}) {
  if (!hasTauri) {
    throw new Error('Disponible únicamente en la app de escritorio Pingulive Studio.');
  }
  return await tauriInvoke(cmd, args);
}

async function setupAgentBridge() {
  const listen = window.__TAURI__?.event?.listen;
  if (!hasTauri) return;
  if (typeof listen !== 'function') {
    throw new Error('El sistema de eventos de Tauri no está disponible.');
  }

  await listen('pingulive-agent-invoke', async ({ payload }) => {
    let result = null;
    let error = null;
    try {
      result = await invokeCmd(payload.command, payload.arguments || {});
    } catch (invokeError) {
      error = String(invokeError?.message || invokeError);
    }

    try {
      await invokeCmd('complete_agent_invocation', {
        id: payload.id,
        result,
        error,
      });
    } catch (completionError) {
      console.error('No se pudo devolver el resultado al agente:', completionError);
    }
  });

  await listen('pingulive-agent-confirmation', async ({ payload }) => {
    const approved = window.confirm(
      `Pingulive · Confirmación del agente\n\n${payload.description}\n\n¿Permitir esta acción?`
    );
    try {
      await invokeCmd('resolve_agent_confirmation', { id: payload.id, approved });
    } catch (error) {
      console.error('No se pudo resolver la confirmación del agente:', error);
    }
  });
}

if (hasTauri) {
  void setupAgentBridge().catch((error) => {
    console.error('No se pudo iniciar el puente para agentes:', error);
  });
}

function escapeHtml(s) {
  return String(s)
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
}

function currentScene() {
  return (
    scenesState.scenes.find((s) => s.id === (selectedSceneId || scenesState.active_scene_id)) ||
    scenesState.scenes[0] ||
    null
  );
}

function currentSource() {
  const scene = currentScene();
  if (!scene) return null;
  return scene.sources.find((s) => s.id === selectedSourceId) || null;
}

// ============================================================
// Status, Platforms & Controls
// ============================================================

function platformRow(p) {
  const dotClass = p.ready && p.enabled ? 'on' : p.enabled ? 'warn' : 'off';
  const note = !p.enabled
    ? 'Deshabilitada'
    : p.ready
      ? 'Lista para emitir'
      : 'Falta URL o stream key';
  const keyText = p.masked_key ? ` · key: ${escapeHtml(p.masked_key)}` : '';
  return `
    <div class="platform">
      <div class="dot ${dotClass}"></div>
      <div>
        <div class="pname">${escapeHtml(p.name)}</div>
        <div class="pmeta">${note}${keyText}</div>
      </div>
      <button class="btn xs" data-toggle-platform="${escapeHtml(p.key)}">${p.enabled ? 'Desactivar' : 'Activar'}</button>
    </div>`;
}

function fmtDuration(ms) {
  const total = Math.max(0, Math.floor(ms / 1000));
  const h = String(Math.floor(total / 3600)).padStart(2, '0');
  const m = String(Math.floor((total % 3600) / 60)).padStart(2, '0');
  const s = String(total % 60).padStart(2, '0');
  return `${h}:${m}:${s}`;
}

async function refreshStatus() {
  if (!hasTauri) return;
  try {
    const [s, cpu] = await Promise.all([
      invokeCmd('get_status'),
      invokeCmd('get_system_stats').catch(() => null),
    ]);

    streamRunning = !!s.running;
    streamStartedAt = s.started_at ? new Date(s.started_at).getTime() : null;

    $('platforms').innerHTML = s.platforms.map(platformRow).join('');
    $('platforms').querySelectorAll('[data-toggle-platform]').forEach((btn) => {
      btn.onclick = () => togglePlatform(btn.dataset.togglePlatform);
    });

    const quickStream = $('btnQuickStream');
    if (quickStream) {
      quickStream.textContent = s.running ? '■ Detener directo' : '▶ Iniciar directo';
      quickStream.className = s.running ? 'btn danger' : 'btn primary';
      quickStream.setAttribute('aria-pressed', String(!!s.running));
    }

    const lines = [`Estado: ${s.running ? 'EN VIVO' : 'detenido'}`];
    if (s.started_at) lines.push('Inicio: ' + s.started_at);
    if (s.outputs?.length) lines.push('Salidas: ' + s.outputs.join(', '));
    if (s.last_log) lines.push('Último log: ' + s.last_log);
    if (s.last_error) lines.push('Error: ' + s.last_error);
    $('log').textContent = lines.join('\n');
    $('log').className = 'log ' + (s.last_error ? 'err' : 'ok');

    updateRecordingUI(s.recording);

    if (cpu && $('footerCpu')) {
      $('footerCpu').textContent = Math.round(cpu.cpu_percent || 0) + '%';
    }

    const stateEl = $('footerState');
    const durEl = $('footerDuration');
    if (stateEl) {
      stateEl.textContent = streamRunning ? '● EN VIVO' : '● OFFLINE';
      stateEl.className = 'footer-state ' + (streamRunning ? 'live' : 'idle');
    }
    if (durEl) {
      durEl.textContent =
        streamRunning && streamStartedAt ? fmtDuration(Date.now() - streamStartedAt) : '00:00:00';
    }
  } catch (e) {
    $('log').textContent = 'Error consultando estado: ' + (e.message || e);
    $('log').className = 'log err';
  }
}

function updateRecordingUI(recording) {
  if (!recording) return;
  const button = $('btnRecord');
  const status = $('recordingStatus');
  const path = $('recordingPath');
  const footerRec = $('footerRecState');

  button.dataset.running = String(recording.running);
  button.setAttribute('aria-pressed', String(!!recording.running));
  button.textContent = recording.running ? '■ Detener grabación' : '● Iniciar grabación';
  button.className = recording.running ? 'btn active-rec' : 'btn primary';

  const menuRec = document.querySelector('[data-menu-action="record"]');
  if (menuRec) {
    menuRec.textContent = recording.running ? 'Detener grabación' : 'Iniciar grabación';
  }

  if (footerRec) {
    footerRec.textContent = recording.running ? '● Grabando' : '';
  }

  status.classList.toggle('error', !!recording.last_error);
  const statusText = recording.last_error
    ? 'Error de grabación: ' + recording.last_error
    : recording.running
      ? 'Grabando escena en disco…'
      : recording.output_path
        ? 'Grabación finalizada.'
        : '';
  if (status.textContent !== statusText) status.textContent = statusText;
  const pathText = recording.output_path
    ? (recording.running ? 'Guardando en: ' : 'Archivo: ') + recording.output_path
    : '';
  if (path.textContent !== pathText) path.textContent = pathText;
}

async function togglePlatform(name) {
  try {
    lastConfig = await invokeCmd('toggle_platform', { name });
    await refreshStatus();
  } catch (e) {
    alert('Error: ' + (e.message || e));
  }
}

async function toggleStreamAction() {
  const btns = [$('btnStart'), $('btnStop'), $('btnQuickStream')].filter(Boolean);
  btns.forEach((b) => (b.disabled = true));
  try {
    await invokeCmd(streamRunning ? 'stop_stream' : 'start_stream');
  } catch (e) {
    alert(e.message || e);
  } finally {
    btns.forEach((b) => (b.disabled = false));
    await refreshStatus();
  }
}

// ============================================================
// Config, Devices & Audio Mixer
// ============================================================

async function loadConfig() {
  if (!hasTauri) return;
  try {
    const c = await invokeCmd('get_config');
    lastConfig = c;
    $('inputKind').value = c.input.kind || 'scene';
    $('inputUrl').value = c.input.url || '';
    syncResolutionSelect(c.encoding.resolution || '1280x720');
    $('encFps').value = c.encoding.fps || 30;
    $('captureFps').value = c.encoding.capture_fps || 60;
    $('transitionMs').value = c.transition_duration_ms || 250;
    $('streamEncoder').value = c.encoding.stream_encoder || 'cpu';
    $('recordingEncoder').value = c.encoding.recording_encoder || 'cpu';
    $('recordingFormat').value = c.encoding.recording_format || 'mp4';
    $('encVbr').value = c.encoding.video_bitrate || '4500k';
    $('encRecVbr').value = c.encoding.recording_video_bitrate || '12000k';
    $('encAbr').value = c.encoding.audio_bitrate || '160k';
    $('encPreset').value = c.encoding.preset || 'veryfast';
    if (!$('encPreset').value) $('encPreset').value = 'veryfast';
    $('encFfmpeg').value = c.encoding.ffmpeg_path || 'ffmpeg';
    $('recDirInput').value = c.recordings_dir || '';

    $('twUrl').value = c.twitch.rtmp_url || '';
    $('ytUrl').value = c.youtube.rtmp_url || '';
    $('xUrl').value = c.twitter.rtmp_url || '';
    $('twKey').value = '';
    $('twKey').placeholder = c.twitch.stream_key || 'pega tu stream key';
    $('ytKey').value = '';
    $('ytKey').placeholder = c.youtube.stream_key || 'pega tu stream key';
    $('xKey').value = '';
    $('xKey').placeholder = c.twitter.stream_key || 'pega tu stream key';

    $('transitionSelect').value = c.transition || 'fade';
    $('encBadge').textContent = `${c.encoding.resolution} · ${c.encoding.fps} FPS`;
    updatePreviewOutputLabel();
    $('footerInputKind').textContent = c.input.kind || 'scene';

    syncAudioMixerFromConfig(c.audio);
  } catch (e) {
    $('saveMsg').textContent = 'Error cargando config: ' + (e.message || e);
  }
}

async function saveConfig() {
  $('saveMsg').textContent = 'Guardando…';
  try {
    const captureFps = Number.parseInt($('captureFps').value, 10);
    const encFps = Number.parseInt($('encFps').value, 10);
    if (!Number.isInteger(captureFps) || captureFps < 1 || captureFps > 60) {
      throw new Error('Los FPS de vista previa deben estar entre 1 y 60.');
    }
    if (!Number.isInteger(encFps) || encFps < 1 || encFps > 60) {
      throw new Error('Los FPS de salida deben estar entre 1 y 60.');
    }
    const payload = {
      input: { kind: $('inputKind').value, url: $('inputUrl').value },
      encoding: {
        resolution: currentResolutionValue() || '1280x720',
        fps: encFps,
        capture_fps: captureFps,
        stream_encoder: $('streamEncoder').value,
        recording_encoder: $('recordingEncoder').value,
        recording_format: $('recordingFormat').value,
        video_bitrate: $('encVbr').value.trim() || '4500k',
        recording_video_bitrate: $('encRecVbr').value.trim() || '12000k',
        audio_bitrate: $('encAbr').value.trim() || '160k',
        preset: $('encPreset').value.trim() || 'veryfast',
        ffmpeg_path: $('encFfmpeg').value.trim() || 'ffmpeg',
      },
      transition: $('transitionSelect').value,
      transition_duration_ms: Number.parseInt($('transitionMs').value || '250', 10),
      recordings_dir: $('recDirInput').value.trim(),
      twitch: {
        name: 'Twitch',
        enabled: lastConfig?.twitch.enabled ?? false,
        rtmp_url: $('twUrl').value,
        stream_key: $('twKey').value,
      },
      youtube: {
        name: 'YouTube',
        enabled: lastConfig?.youtube.enabled ?? false,
        rtmp_url: $('ytUrl').value,
        stream_key: $('ytKey').value,
      },
      twitter: {
        name: 'X (Twitter)',
        enabled: lastConfig?.twitter.enabled ?? false,
        rtmp_url: $('xUrl').value,
        stream_key: $('xKey').value,
      },
    };
    const c = await invokeCmd('update_config', { payload });
    lastConfig = c;
    $('recDirInput').value = c.recordings_dir || '';
    $('twKey').value = '';
    $('ytKey').value = '';
    $('xKey').value = '';
    $('twKey').placeholder = c.twitch.stream_key || 'pega tu stream key';
    $('ytKey').placeholder = c.youtube.stream_key || 'pega tu stream key';
    $('xKey').placeholder = c.twitter.stream_key || 'pega tu stream key';
    $('encBadge').textContent = `${c.encoding.resolution} · ${c.encoding.fps} FPS`;
    updatePreviewOutputLabel();
    $('footerInputKind').textContent = c.input.kind || 'scene';
    $('saveMsg').textContent = 'Configuración guardada.';
    await refreshGpuBadge();
    await refreshStatus();
  } catch (e) {
    $('saveMsg').textContent = 'Error: ' + (e.message || e);
  }
}

async function refreshGpuBadge() {
  if (!hasTauri) return;
  try {
    const cap = await invokeCmd('get_gpu_capability');
    const el = $('gpuBadge');
    el.textContent = cap.available ? 'GPU: ' + cap.label : 'GPU: no disponible (CPU)';
    el.style.color = cap.available ? '#8ee6c8' : '#b9c7de';
  } catch (_) {}
}

async function loadDevices() {
  if (!hasTauri) return;
  try {
    const [targets, cams, audio, picker] = await Promise.all([
      invokeCmd('list_capture_targets'),
      invokeCmd('list_cameras'),
      invokeCmd('list_audio_devices'),
      invokeCmd('get_window_picker').catch(() => ({ mode: 'portal', windows: [] })),
    ]);
    captureTargets = targets || [];
    cameraDevices = cams || [];
    audioDevices = audio || [];
    windowPicker = picker || { mode: 'portal', windows: [] };
    renderAudioSelects();
    if (lastConfig?.audio) syncAudioMixerFromConfig(lastConfig.audio);
    updateSourceProps();
  } catch (e) {
    console.error('Error cargando dispositivos:', e);
  }
}

function renderAudioSelects() {
  if (lastConfig?.audio) syncAudioMixerFromConfig(lastConfig.audio);
}

const audioState = {
  desktop: { enabled: true, device: 'default', volume: 1.0, muted: false, monitoring: false },
  mic: { enabled: true, device: 'default', volume: 1.0, muted: false, monitoring: false },
};

const vuPeaks = {
  desktop: { l: -60, r: -60, holdL: -60, holdR: -60, holdTimeL: 0, holdTimeR: 0 },
  mic: { l: -60, r: -60, holdL: -60, holdR: -60, holdTimeL: 0, holdTimeR: 0 },
};

function faderToGain(pos) {
  const clamped = Math.max(0, Math.min(1, pos));
  return clamped <= 0.005 ? 0 : Math.pow(clamped, 3);
}

function gainToFader(gain) {
  const clamped = Math.max(0, Math.min(1, gain));
  return clamped <= 0.0001 ? 0 : Math.cbrt(clamped);
}

function gainToDbText(gain) {
  if (gain <= 0.0005) return '-inf dB';
  const db = 20 * Math.log10(gain);
  return (db >= -0.05 ? '0.0' : db.toFixed(1)) + ' dB';
}

function updateChannelVisual(key) {
  const ch = audioState[key];
  const prefix = key === 'desktop' ? 'desktop' : 'mic';
  const strip = $(key === 'desktop' ? 'stripDesktop' : 'stripMic');
  const fader = $(prefix + 'Fader');
  const fill = $(prefix + 'FaderFill');
  const thumb = $(prefix + 'FaderThumb');
  const dbLabel = $(prefix + 'DbLabel');
  const muteBtn = $(key === 'desktop' ? 'btnDesktopMute' : 'btnMicMute');
  const monBtn = $(key === 'desktop' ? 'btnDesktopMonitor' : 'btnMicMonitor');
  const hint = $(prefix + 'DeviceHint');

  if (!strip || !fader) return;
  strip.classList.toggle('disabled', !ch.enabled);
  strip.classList.toggle('muted', !!ch.muted);

  const pos = gainToFader(ch.volume ?? 1.0);
  const pct = Math.round(pos * 100);
  fill.style.height = pct + '%';
  // Match inner track bounds (6px top/bottom padding inside .v-fader)
  thumb.style.bottom = `calc(6px + (100% - 12px) * ${pos})`;
  fader.setAttribute('aria-valuenow', String(pct));
  fader.setAttribute(
    'aria-valuetext',
    `${pct} por ciento, ${gainToDbText(ch.volume ?? 1.0)}`
  );
  dbLabel.textContent = !ch.enabled || ch.muted ? '-inf dB' : gainToDbText(ch.volume ?? 1.0);

  muteBtn.textContent = ch.muted ? '🔇' : '🔊';
  muteBtn.setAttribute('aria-pressed', String(!!ch.muted));
  muteBtn.setAttribute(
    'aria-label',
    `${ch.muted ? 'Activar sonido' : 'Silenciar'} ${key === 'desktop' ? 'audio del escritorio' : 'micrófono'}`
  );
  muteBtn.classList.toggle('muted-on', !!ch.muted);
  monBtn.textContent = '🎧';
  monBtn.setAttribute('aria-pressed', String(!!ch.monitoring));
  monBtn.setAttribute(
    'aria-label',
    `${ch.monitoring ? 'Desactivar' : 'Activar'} monitorización de ${key === 'desktop' ? 'audio del escritorio' : 'micrófono'}`
  );
  monBtn.style.opacity = ch.monitoring ? '1' : '0.5';
  monBtn.classList.toggle('monitor-on', !!ch.monitoring);
  monBtn.title = ch.monitoring
    ? 'Monitorización activa (escuchando)'
    : 'Monitorización desactivada (clic para escuchar)';

  const isMon = key === 'desktop';
  const match = audioDevices.find(
    (d) => d.id === ch.device && (ch.device !== 'default' || d.is_monitor === isMon)
  );
  if (hint) {
    const label = match ? match.name : ch.device === 'default' ? 'Predeterminado' : ch.device;
    hint.textContent = label;
    hint.title = label;
  }
}

function syncAudioMixerFromConfig(audio) {
  if (!audio) return;
  if (audio.desktop) audioState.desktop = { ...audioState.desktop, ...audio.desktop };
  if (audio.mic) audioState.mic = { ...audioState.mic, ...audio.mic };
  updateChannelVisual('desktop');
  updateChannelVisual('mic');
}

let audioSaveTimer = null;
function pushAudioUpdate(immediate = false) {
  const payload = {
    desktop: { ...audioState.desktop },
    mic: { ...audioState.mic },
  };
  clearTimeout(audioSaveTimer);
  const send = async () => {
    try {
      lastConfig = await invokeCmd('update_audio', { audio: payload });
    } catch (e) {
      console.error('Error guardando audio:', e);
    }
  };
  if (immediate) {
    send();
  } else {
    audioSaveTimer = setTimeout(send, 100);
  }
}

function setupVerticalFader(key) {
  const fader = $(key === 'desktop' ? 'desktopFader' : 'micFader');
  if (!fader) return;
  let dragging = false;

  const applyClientY = (clientY, finalSave) => {
    const rect = fader.getBoundingClientRect();
    const usable = Math.max(20, rect.height - 12);
    const rel = 1 - (clientY - (rect.top + 6)) / usable;
    const pos = Math.max(0, Math.min(1, rel));
    audioState[key].volume = faderToGain(pos);
    updateChannelVisual(key);
    pushAudioUpdate(finalSave);
  };

  fader.addEventListener('pointerdown', (ev) => {
    if (ev.button !== 0) return;
    ev.preventDefault();
    dragging = true;
    fader.setPointerCapture(ev.pointerId);
    applyClientY(ev.clientY, false);
  });
  fader.addEventListener('pointermove', (ev) => {
    if (dragging) applyClientY(ev.clientY, false);
  });
  const end = (ev) => {
    if (!dragging) return;
    dragging = false;
    applyClientY(ev.clientY, true);
  };
  fader.addEventListener('pointerup', end);
  fader.addEventListener('pointercancel', end);
  fader.addEventListener('dblclick', () => {
    audioState[key].volume = 1.0;
    updateChannelVisual(key);
    pushAudioUpdate(true);
  });
  fader.addEventListener(
    'wheel',
    (ev) => {
      ev.preventDefault();
      const currPos = gainToFader(audioState[key].volume ?? 1.0);
      const nextPos = Math.max(0, Math.min(1, currPos + (ev.deltaY < 0 ? 0.04 : -0.04)));
      audioState[key].volume = faderToGain(nextPos);
      updateChannelVisual(key);
      pushAudioUpdate(false);
    },
    { passive: false }
  );
  fader.addEventListener('keydown', (ev) => {
    if (!['ArrowUp', 'ArrowDown', 'Home', 'End', 'PageUp', 'PageDown'].includes(ev.key)) return;
    ev.preventDefault();
    const currPos = gainToFader(audioState[key].volume ?? 1.0);
    const step = ev.shiftKey || ev.key.startsWith('Page') ? 0.1 : 0.04;
    const nextPos = ev.key === 'Home'
      ? 0
      : ev.key === 'End'
        ? 1
        : Math.max(
            0,
            Math.min(
              1,
              currPos + (ev.key === 'ArrowUp' || ev.key === 'PageUp' ? step : -step)
            )
          );
    audioState[key].volume = faderToGain(nextPos);
    updateChannelVisual(key);
    pushAudioUpdate(true);
  });
}

function drawVuMeter(canvas, rawL, rawR, peakObj, ch) {
  if (!canvas) return;
  // Ensure canvas height matches CSS layout crispness
  const targetH = Math.max(76, Math.round(canvas.clientHeight || 132));
  if (canvas.height !== targetH) canvas.height = targetH;

  const ctx = canvas.getContext('2d');
  const w = canvas.width;
  const h = canvas.height;
  ctx.clearRect(0, 0, w, h);

  const padTop = 5;
  const padBot = 5;
  const barH = h - padTop - padBot;
  const barW = 7;
  const xL = 2;
  const xR = 11;
  const scaleX = 22;

  const isMuted = !ch.enabled || ch.muted || (ch.volume ?? 1) <= 0.0005;
  const faderDb = isMuted ? -60 : 20 * Math.log10(Math.max(0.001, ch.volume ?? 1));
  const effL = isMuted ? -60 : Math.max(-60, Math.min(0, rawL + faderDb));
  const effR = isMuted ? -60 : Math.max(-60, Math.min(0, rawR + faderDb));

  const now = performance.now();
  if (effL >= peakObj.holdL || now - peakObj.holdTimeL > 1100) {
    peakObj.holdL = effL;
    peakObj.holdTimeL = now;
  } else {
    peakObj.holdL = Math.max(-60, peakObj.holdL - 0.6);
  }
  if (effR >= peakObj.holdR || now - peakObj.holdTimeR > 1100) {
    peakObj.holdR = effR;
    peakObj.holdTimeR = now;
  } else {
    peakObj.holdR = Math.max(-60, peakObj.holdR - 0.6);
  }

  const dbToY = (db) => {
    const norm = (Math.max(-60, Math.min(0, db)) + 60) / 60;
    return padTop + barH * (1 - norm);
  };

  const yRedEnd = dbToY(-9);
  const yWarnEnd = dbToY(-20);
  const yBottom = padTop + barH;

  // Draw dim background zones for L & R
  for (const bx of [xL, xR]) {
    ctx.fillStyle = isMuted ? '#3b1c21' : '#63141b';
    ctx.fillRect(bx, padTop, barW, yRedEnd - padTop);
    ctx.fillStyle = isMuted ? '#3e351e' : '#5e4711';
    ctx.fillRect(bx, yRedEnd, barW, yWarnEnd - yRedEnd);
    ctx.fillStyle = isMuted ? '#1f3624' : '#144d1d';
    ctx.fillRect(bx, yWarnEnd, barW, yBottom - yWarnEnd);
  }

  // Draw bright lit bars
  const drawBar = (bx, db) => {
    if (db <= -59.5) return;
    const yTop = dbToY(db);
    // Green section (-60..-20)
    if (yTop < yBottom) {
      const gTop = Math.max(yTop, yWarnEnd);
      if (gTop < yBottom) {
        ctx.fillStyle = isMuted ? '#4f5d6b' : '#26db45';
        ctx.fillRect(bx, gTop, barW, yBottom - gTop);
      }
    }
    // Amber section (-20..-9)
    if (yTop < yWarnEnd) {
      const aTop = Math.max(yTop, yRedEnd);
      if (aTop < yWarnEnd) {
        ctx.fillStyle = isMuted ? '#687382' : '#d6a420';
        ctx.fillRect(bx, aTop, barW, yWarnEnd - aTop);
      }
    }
    // Red section (-9..0)
    if (yTop < yRedEnd) {
      ctx.fillStyle = isMuted ? '#7b8594' : '#e63535';
      ctx.fillRect(bx, yTop, barW, yRedEnd - yTop);
    }
  };

  drawBar(xL, effL);
  drawBar(xR, effR);

  // Peak hold lines
  if (!isMuted && peakObj.holdL > -59) {
    ctx.fillStyle = '#090b10';
    ctx.fillRect(xL, Math.round(dbToY(peakObj.holdL)) - 1, barW, 2);
  }
  if (!isMuted && peakObj.holdR > -59) {
    ctx.fillStyle = '#090b10';
    ctx.fillRect(xR, Math.round(dbToY(peakObj.holdR)) - 1, barW, 2);
  }

  // Scale ticks & dB labels (0, -6, -12, ..., -60)
  ctx.font = '9px Inter, system-ui, sans-serif';
  ctx.textBaseline = 'middle';
  ctx.fillStyle = '#9aa6bd';
  ctx.strokeStyle = '#6f7c94';
  ctx.lineWidth = 1;
  for (let db = 0; db >= -60; db -= 6) {
    const y = Math.round(dbToY(db)) + 0.5;
    ctx.beginPath();
    ctx.moveTo(scaleX, y);
    ctx.lineTo(scaleX + 3, y);
    ctx.stroke();
    ctx.fillText(String(db), scaleX + 5, y);
  }
}

let meterLoopStarted = false;
function startAudioMeterLoop() {
  if (meterLoopStarted) return;
  meterLoopStarted = true;

  async function tick() {
    while (true) {
      if (hasTauri && !document.hidden) {
        try {
          const lv = await invokeCmd('get_audio_levels');
          drawVuMeter(
            $('desktopVuCanvas'),
            lv.desktop?.left_db ?? -60,
            lv.desktop?.right_db ?? -60,
            vuPeaks.desktop,
            audioState.desktop
          );
          drawVuMeter(
            $('micVuCanvas'),
            lv.mic?.left_db ?? -60,
            lv.mic?.right_db ?? -60,
            vuPeaks.mic,
            audioState.mic
          );
          if (lv.desktop?.resolved_device && audioState.desktop.device === 'default') {
            const devObj = audioDevices.find((d) => d.id === lv.desktop.resolved_device);
            if (devObj && $('desktopDeviceHint')) {
              $('desktopDeviceHint').textContent = devObj.name;
              $('desktopDeviceHint').title = devObj.name;
            }
          }
          if (lv.mic?.resolved_device && audioState.mic.device === 'default') {
            const devObj = audioDevices.find((d) => d.id === lv.mic.resolved_device);
            if (devObj && $('micDeviceHint')) {
              $('micDeviceHint').textContent = devObj.name;
              $('micDeviceHint').title = devObj.name;
            }
          }
        } catch (_) {}
      }
      await new Promise((r) => setTimeout(r, 50));
    }
  }
  tick();
}

function openChannelDeviceMenu(key, anchorEl) {
  const ch = audioState[key];
  const isMonitor = key === 'desktop';
  const matching = audioDevices.filter((d) => d.is_monitor === isMonitor);
  const items = [
    {
      label: (ch.enabled ? '✓ Canal activado' : 'Activar canal'),
      action: () => {
        audioState[key].enabled = !audioState[key].enabled;
        updateChannelVisual(key);
        pushAudioUpdate(true);
      },
    },
  ];
  for (const dev of matching) {
    const selected = ch.device === dev.id;
    items.push({
      label: (selected ? '● ' : '   ') + dev.name,
      action: () => {
        audioState[key].device = dev.id;
        audioState[key].enabled = true;
        updateChannelVisual(key);
        pushAudioUpdate(true);
      },
    });
  }
  items.push({
    label: '↻ Detectar dispositivos de sonido',
    action: () => loadDevices(),
  });
  const rect = anchorEl.getBoundingClientRect();
  showContextMenu(rect.left, rect.bottom + 2, items, anchorEl);
}

// ============================================================
// Scenes & Sources
// ============================================================

const KIND_LABELS = {
  screen_capture: 'pantalla',
  window_capture: 'ventana',
  camera: 'cámara',
  image: 'imagen',
  media: 'vídeo',
  text: 'texto',
  color: 'fondo',
  browser: 'navegador',
};

function renderScenes() {
  const list = $('sceneList');
  list.innerHTML = '';
  const activeId = selectedSceneId || scenesState.active_scene_id;
  for (const scene of scenesState.scenes) {
    const el = document.createElement('button');
    el.type = 'button';
    el.className = 'dock-item scene-button' + (scene.id === activeId ? ' active' : '');
    el.setAttribute('aria-pressed', String(scene.id === activeId));
    el.setAttribute('aria-haspopup', 'menu');
    el.setAttribute('aria-expanded', 'false');
    el.setAttribute('aria-controls', 'contextMenu');
    el.setAttribute('aria-label', `Seleccionar escena ${scene.name}, ${scene.sources.length} fuentes`);
    el.innerHTML = `<div class="left"><span>${escapeHtml(scene.name)}</span></div><span class="meta">${scene.sources.length}</span>`;
    el.onclick = async () => {
      try {
        scenesState = await invokeCmd('set_active_scene', { payload: { scene_id: scene.id } });
        selectedSceneId = scenesState.active_scene_id;
        selectedSourceId = scenesState.active_source_id;
        renderScenes();
        renderSources();
        syncPreviewStatus();
      } catch (e) {
        console.error(e);
      }
    };
    el.ondblclick = () => renameScenePrompt(scene);
    const showSceneMenu = (x, y) => showContextMenu(x, y, [
      { label: 'Renombrar escena', action: () => renameScenePrompt(scene) },
      { label: 'Eliminar escena', danger: true, action: () => deleteScene(scene.id) },
    ], el);
    el.oncontextmenu = (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      showSceneMenu(ev.clientX, ev.clientY);
    };
    el.onkeydown = (ev) => {
      if (ev.key !== 'ContextMenu' && !(ev.key === 'F10' && ev.shiftKey)) return;
      ev.preventDefault();
      const rect = el.getBoundingClientRect();
      showSceneMenu(rect.left, rect.bottom);
    };
    list.appendChild(el);
  }
}

function renderSources() {
  const list = $('sourceList');
  list.innerHTML = '';
  const scene = currentScene();
  if (!scene) {
    list.innerHTML = '<div class="muted" style="padding:10px;">Sin escena</div>';
    updateSourceProps();
    renderGizmo();
    return;
  }
  if (!scene.sources.length) {
    list.innerHTML = '<div class="muted" style="padding:10px;">Sin fuentes. Pulsa "+ Fuente".</div>';
    updateSourceProps();
    renderGizmo();
    return;
  }

  if (!selectedSourceId || !scene.sources.some((s) => s.id === selectedSourceId)) {
    selectedSourceId = scene.sources[0].id;
  }

  // Render top-most layer first (OBS convention: top of list draws on top!)
  const ordered = [...scene.sources].reverse();
  for (const src of ordered) {
    const el = document.createElement('div');
    el.className = 'dock-item' + (src.id === selectedSourceId ? ' active' : '');
    el.dataset.sourceId = src.id;
    const kindLabel = KIND_LABELS[src.kind] || src.kind;
    el.innerHTML = `
      <div class="left">
        <button class="source-select" type="button" aria-pressed="${src.id === selectedSourceId}" aria-haspopup="menu" aria-expanded="false" aria-controls="contextMenu">
          <span>${escapeHtml(src.name)}</span>
        </button>
        <button class="eye ${src.enabled ? '' : 'off'}" type="button" title="${src.enabled ? 'Ocultar' : 'Mostrar'} ${escapeHtml(src.name)}" aria-label="Visibilidad de ${escapeHtml(src.name)}" aria-pressed="${src.enabled}">${src.enabled ? '👁' : '🚫'}</button>
        <button class="lock ${src.settings?.locked ? 'on' : ''}" type="button" title="${src.settings?.locked ? 'Desbloquear posición' : 'Fijar posición'} ${escapeHtml(src.name)}" aria-label="Bloqueo de posición de ${escapeHtml(src.name)}" aria-pressed="${!!src.settings?.locked}">${src.settings?.locked ? '🔒' : '🔓'}</button>
      </div>
      <span class="meta">${escapeHtml(kindLabel)}</span>`;
    const selectButton = el.querySelector('.source-select');
    selectButton.setAttribute('aria-label', `Seleccionar fuente ${src.name}, ${kindLabel}`);
    selectButton.dataset.sourceId = src.id;
    selectButton.onclick = async () => {
      selectedSourceId = src.id;
      try {
        scenesState = await invokeCmd('set_active_source', {
          payload: { scene_id: scene.id, source_id: src.id },
        });
      } catch (e) {
        console.error(e);
      }
      renderSources();
      syncPreviewStatus();
    };
    el.ondblclick = (ev) => {
      if (ev.target.closest('.eye') || ev.target.closest('.lock')) return;
      renameSourcePrompt(scene, src);
    };
    const showSourceMenu = (x, y) => {
      selectedSourceId = src.id;
      renderSources();
      const focusTarget = [...list.querySelectorAll('.source-select')]
        .find((button) => button.dataset.sourceId === src.id);
      showContextMenu(x, y, [
        { label: 'Configurar fuente', action: () => openSourceProperties(scene, src) },
        { label: 'Renombrar fuente', action: () => renameSourcePrompt(scene, src) },
        {
          label: 'Pantalla completa',
          action: () => applyTransformPreset(scene, src, {
            x: 0, y: 0, width: 1, height: 1, fit_mode: 'contain',
          }),
        },
        { label: 'Eliminar fuente', danger: true, action: () => deleteSource(scene.id, src.id) },
      ], focusTarget);
    };
    el.oncontextmenu = (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      showSourceMenu(ev.clientX, ev.clientY);
    };
    selectButton.onkeydown = (ev) => {
      if (ev.key !== 'ContextMenu' && !(ev.key === 'F10' && ev.shiftKey)) return;
      ev.preventDefault();
      const rect = selectButton.getBoundingClientRect();
      showSourceMenu(rect.left, rect.bottom);
    };
    el.querySelector('.eye').onclick = async (ev) => {
      ev.stopPropagation();
      try {
        scenesState = await invokeCmd('toggle_source', {
          payload: { scene_id: scene.id, source_id: src.id },
        });
        renderScenes();
        renderSources();
        syncPreviewStatus();
      } catch (e) {
        alert(e.message || e);
      }
    };
    el.querySelector('.lock').onclick = async (ev) => {
      ev.stopPropagation();
      try {
        await saveSourcePatch(scene, src, {
          settings: { ...(src.settings || {}), locked: !src.settings?.locked },
        });
        renderSources();
      } catch (e) {
        alert(e.message || e);
      }
    };
    list.appendChild(el);
  }
  updateSourceProps();
  renderGizmo();
}

function updateSourceProps() {
  const src = currentSource();
  const box = $('sourceProps');
  const sections = [
    'screenSourceProps',
    'windowSourceProps',
    'cameraSourceProps',
    'imageSourceProps',
    'mediaSourceProps',
    'textSourceProps',
    'colorSourceProps',
    'browserSourceProps',
  ];
  sections.forEach((id) => ($(id).style.display = 'none'));

  if (!src) {
    box.style.display = 'none';
    return;
  }
  box.style.display = 'block';
  $('propSourceName').textContent = src.name;

  const t = src.transform || { x: 0, y: 0, width: 1, height: 1, opacity: 1, fit_mode: 'contain' };
  const opPct = Math.round((t.opacity ?? 1) * 100);
  $('propOpacity').value = opPct;
  $('propOpacityVal').textContent = opPct + '%';
  $('propFitMode').value = t.fit_mode || 'contain';

  const s = src.settings || {};
  if (src.kind === 'screen_capture') {
    $('screenSourceProps').style.display = 'block';
    const sel = $('captureTargetSelect');
    sel.innerHTML = '';
    for (const target of captureTargets) {
      const opt = document.createElement('option');
      opt.value = target.id;
      opt.textContent = target.name;
      if (s.display === target.id) opt.selected = true;
      sel.appendChild(opt);
    }
    const isPortal = (scenesState.portal_active_sources || []).includes(src.id);
    $('targetMsg').textContent = isPortal ? 'Captura activa.' : '';
  } else if (src.kind === 'window_capture') {
    $('windowSourceProps').style.display = 'block';
    const isPortal = (scenesState.portal_active_sources || []).includes(src.id);
    const listMode = windowPicker.mode === 'list';
    $('windowPortalRow').style.display = listMode ? 'none' : 'flex';
    $('windowListRow').style.display = listMode ? 'block' : 'none';
    if (listMode) {
      const sel = $('windowSelect');
      sel.innerHTML = '';
      for (const w of windowPicker.windows) {
        const opt = document.createElement('option');
        opt.value = w.id;
        opt.textContent = w.title;
        if ((s.device || '') === w.id) opt.selected = true;
        sel.appendChild(opt);
      }
      if (!windowPicker.windows.length) {
        const opt = document.createElement('option');
        opt.value = '';
        opt.textContent = 'No se detectaron ventanas';
        sel.appendChild(opt);
      }
      $('windowListMsg').textContent = isPortal
        ? 'Captura de ventana activa.'
        : s.device
          ? 'Ventana: ' + s.device
          : 'Elige una ventana y pulsa "Aplicar ventana".';
    } else {
      $('btnSelectWindow').style.display = windowPicker.mode === 'portal' ? '' : 'none';
      $('windowTargetMsg').textContent = isPortal
        ? 'Captura de ventana activa.'
        : windowPicker.mode === 'unsupported'
          ? 'La captura de ventanas no está soportada en este sistema; usa captura de pantalla.'
          : 'Pulsa "Seleccionar ventana…" para capturar.';
    }
  } else if (src.kind === 'camera') {
    $('cameraSourceProps').style.display = 'block';
    const sel = $('cameraDeviceSelect');
    sel.innerHTML = '';
    if (!cameraDevices.length) {
      const opt = document.createElement('option');
      opt.value = '';
      opt.textContent = 'No se detectaron cámaras';
      sel.appendChild(opt);
    } else {
      for (const cam of cameraDevices) {
        const opt = document.createElement('option');
        opt.value = cam.id;
        opt.textContent = cam.name;
        if ((s.device || cameraDevices[0]?.id) === cam.id) opt.selected = true;
        sel.appendChild(opt);
      }
    }
  } else if (src.kind === 'image') {
    $('imageSourceProps').style.display = 'block';
    $('imagePathInput').value = s.path || '';
  } else if (src.kind === 'media') {
    $('mediaSourceProps').style.display = 'block';
    $('mediaPathInput').value = s.path || '';
    $('mediaLoopCheck').checked = s.loop_media !== false;
  } else if (src.kind === 'text') {
    $('textSourceProps').style.display = 'block';
    $('textContentInput').value = s.text || 'Pingulive Studio';
    $('textFontSizeInput').value = s.font_size || 48;
    $('textColorInput').value = s.color || '#ffffff';
    $('textBgInput').value = s.bg_color || '';
  } else if (src.kind === 'color') {
    $('colorSourceProps').style.display = 'block';
    $('colorPickerInput').value = s.color && s.color.startsWith('#') ? s.color : '#1d2230';
  } else if (src.kind === 'browser') {
    $('browserSourceProps').style.display = 'block';
    $('browserUrlInput').value = s.url || '';
  }
}

async function saveSourcePatch(scene, src, patch) {
  scenesState = await invokeCmd('update_source', {
    payload: {
      scene_id: scene.id,
      source_id: src.id,
      name: patch.name ?? null,
      transform: patch.transform ?? null,
      settings: patch.settings ?? null,
    },
  });
  renderScenes();
  renderSources();
}

async function applyTransformPreset(scene, src, partial) {
  const next = { ...(src.transform || { x: 0, y: 0, width: 1, height: 1, opacity: 1, fit_mode: 'contain' }), ...partial };
  try {
    await saveSourcePatch(scene, src, { transform: next });
  } catch (e) {
    alert(e.message || e);
  }
}

async function renameScenePrompt(scene) {
  const name = prompt('Nuevo nombre de la escena:', scene.name);
  if (!name || !name.trim()) return;
  try {
    scenesState = await invokeCmd('rename_scene', { payload: { scene_id: scene.id, name } });
    renderScenes();
  } catch (e) {
    alert(e.message || e);
  }
}

async function renameSourcePrompt(scene, src) {
  const name = prompt('Nuevo nombre de la fuente:', src.name);
  if (!name || !name.trim()) return;
  try {
    await saveSourcePatch(scene, src, { name: name.trim() });
  } catch (e) {
    alert(e.message || e);
  }
}

async function deleteScene(sceneId) {
  if (!confirm('¿Eliminar escena?')) return;
  try {
    scenesState = await invokeCmd('remove_scene', { payload: { scene_id: sceneId } });
    selectedSceneId = scenesState.active_scene_id;
    selectedSourceId = scenesState.active_source_id;
    renderScenes();
    renderSources();
    syncPreviewStatus();
  } catch (e) {
    alert(e.message || e);
  }
}

async function deleteSource(sceneId, sourceId) {
  try {
    scenesState = await invokeCmd('remove_source', {
      payload: { scene_id: sceneId, source_id: sourceId },
    });
    if (selectedSourceId === sourceId) selectedSourceId = scenesState.active_source_id;
    renderScenes();
    renderSources();
    syncPreviewStatus();
  } catch (e) {
    alert(e.message || e);
  }
}

async function loadScenes() {
  if (!hasTauri) {
    $('sceneList').innerHTML = '<div class="muted" style="padding:10px;">Disponible en la app de escritorio</div>';
    return;
  }
  try {
    scenesState = await invokeCmd('get_scenes');
    selectedSceneId = scenesState.active_scene_id;
    selectedSourceId = scenesState.active_source_id;
    renderScenes();
    renderSources();
    syncPreviewStatus();
  } catch (e) {
    console.error(e);
  }
}

// ============================================================
// Interactive Canvas Transform Gizmo
// ============================================================

function updatePreviewOutputLabel() {
  const resolution = lastConfig?.encoding?.resolution || currentResolutionValue() || '1280x720';
  const label = $('previewOutputLabel');
  if (label) label.textContent = `Salida · ${resolution}`;
}

// ============================================================
// Preview zoom & pan
// ============================================================

let previewZoom = 1;
let previewPan = { x: 0, y: 0 };
const PREVIEW_ZOOM_MIN = 0.5;
const PREVIEW_ZOOM_MAX = 8;

function applyPreviewZoom() {
  const stage = $('previewStage');
  if (!stage) return;
  stage.style.transform = `translate(${previewPan.x}px, ${previewPan.y}px) scale(${previewZoom})`;
}

function setPreviewZoom(next, anchorX, anchorY) {
  const container = $('previewContainer');
  const clamped = Math.min(PREVIEW_ZOOM_MAX, Math.max(PREVIEW_ZOOM_MIN, next));
  if (!container || clamped === previewZoom) {
    previewZoom = clamped;
    applyPreviewZoom();
    return;
  }
  const rect = container.getBoundingClientRect();
  const px = anchorX ?? rect.width / 2;
  const py = anchorY ?? rect.height / 2;
  const k = clamped / previewZoom;
  previewPan.x = px - k * (px - previewPan.x);
  previewPan.y = py - k * (py - previewPan.y);
  previewZoom = clamped;
  applyPreviewZoom();
}

function resetPreviewZoom() {
  previewZoom = 1;
  previewPan = { x: 0, y: 0 };
  applyPreviewZoom();
}

function updatePreviewLayout() {
  const stage = $('previewStage');
  const outputCanvas = $('previewCanvas');
  const workspaceCanvas = $('previewWorkspaceCanvas');
  const frame = $('previewOutputFrame');
  if (!stage || !outputCanvas || !frame) return;

  let stageRect;
  if (workspacePreviewAvailable && workspaceCanvas?.width && workspaceCanvas?.height) {
    workspaceCanvas.style.display = 'block';
    workspaceCanvas.style.left = '50%';
    workspaceCanvas.style.top = '50%';
    workspaceCanvas.style.transform = 'translate(-50%, -50%)';
    const workspaceWidth = workspaceCanvas.offsetWidth;
    const workspaceHeight = workspaceCanvas.offsetHeight;
    const workspaceLeft = (stage.clientWidth - workspaceWidth) / 2;
    const workspaceTop = (stage.clientHeight - workspaceHeight) / 2;
    workspaceCanvas.style.left = `${workspaceLeft}px`;
    workspaceCanvas.style.top = `${workspaceTop}px`;
    workspaceCanvas.style.transform = 'none';
    const [x, y, width, height] = previewStageRect || [1 / 7, 1 / 7, 5 / 7, 5 / 7];
    stageRect = {
      left: workspaceLeft + x * workspaceWidth,
      top: workspaceTop + y * workspaceHeight,
      width: width * workspaceWidth,
      height: height * workspaceHeight,
    };
    outputCanvas.style.left = `${stageRect.left}px`;
    outputCanvas.style.top = `${stageRect.top}px`;
    outputCanvas.style.width = `${stageRect.width}px`;
    outputCanvas.style.height = `${stageRect.height}px`;
    outputCanvas.style.maxWidth = 'none';
    outputCanvas.style.maxHeight = 'none';
    outputCanvas.style.transform = 'none';
  } else {
    if (workspaceCanvas) workspaceCanvas.style.display = 'none';
    outputCanvas.style.left = '50%';
    outputCanvas.style.top = '50%';
    outputCanvas.style.width = 'auto';
    outputCanvas.style.height = 'auto';
    outputCanvas.style.maxWidth = '100%';
    outputCanvas.style.maxHeight = '100%';
    outputCanvas.style.transform = 'translate(-50%, -50%)';
    const canvasWidth = outputCanvas.offsetWidth;
    const canvasHeight = outputCanvas.offsetHeight;
    const canvasLeft = (stage.clientWidth - canvasWidth) / 2;
    const canvasTop = (stage.clientHeight - canvasHeight) / 2;
    outputCanvas.style.left = `${canvasLeft}px`;
    outputCanvas.style.top = `${canvasTop}px`;
    outputCanvas.style.transform = 'none';
    stageRect = {
      left: canvasLeft,
      top: canvasTop,
      width: canvasWidth,
      height: canvasHeight,
    };
  }

  frame.style.left = `${stageRect.left}px`;
  frame.style.top = `${stageRect.top}px`;
  frame.style.width = `${stageRect.width}px`;
  frame.style.height = `${stageRect.height}px`;
  renderGizmo();
}

function getCanvasDisplayRect() {
  const frame = $('previewOutputFrame');
  const layer = $('gizmoLayer');
  if (!frame || !layer) return null;
  if (frame.offsetWidth <= 0 || frame.offsetHeight <= 0) return null;
  return {
    left: frame.offsetLeft - layer.offsetLeft,
    top: frame.offsetTop - layer.offsetTop,
    width: frame.offsetWidth,
    height: frame.offsetHeight,
  };
}

function getSourceAspectInCanvas(src) {
  if (src.kind !== 'screen_capture') return null;
  const target = captureTargets.find((item) => item.id === src.settings?.display);
  const canvas = $('previewCanvas');
  if (!target || !canvas?.width || !canvas?.height || !target.width || !target.height) return null;
  return (target.width / target.height) / (canvas.width / canvas.height);
}

function renderGizmo() {
  const layer = $('gizmoLayer');
  if (!layer || gizmoDragActive) return;
  layer.innerHTML = '';
  const src = currentSource();
  const scene = currentScene();
  if (!src || !scene || !src.enabled || src.settings?.locked) return;
  const rect = getCanvasDisplayRect();
  if (!rect || rect.width < 10 || rect.height < 10) return;

  const t = src.transform || { x: 0, y: 0, width: 1, height: 1, opacity: 1, fit_mode: 'contain' };
  const box = document.createElement('div');
  box.className = 'gizmo-box';
  box.style.left = rect.left + t.x * rect.width + 'px';
  box.style.top = rect.top + t.y * rect.height + 'px';
  box.style.width = t.width * rect.width + 'px';
  box.style.height = t.height * rect.height + 'px';

  const label = document.createElement('div');
  label.className = 'gizmo-label';
  label.textContent = src.name;
  box.appendChild(label);

  const handle = document.createElement('div');
  handle.className = 'gizmo-handle';
  box.appendChild(handle);

  let mode = null;
  let startX = 0;
  let startY = 0;
  let dragZoom = 1;
  let orig = { ...t };
  let live = { ...t };
  let previewUpdatesAvailable = true;
  let gizmoChannelBusy = false;
  let gizmoPreviewPayload = null;
  let gizmoPersistPayload = null;
  const snapTolerance = 12;

  const nearestSnap = (value, size, extent) => {
    const candidates = [0, 1 - size];
    let nearest = null;
    for (const candidate of candidates) {
      const distance = Math.abs(candidate - value) * extent;
      if (distance <= snapTolerance && (!nearest || distance < nearest.distance)) {
        nearest = { value: candidate, distance };
      }
    }
    return nearest;
  };

  // Canal único y serializado: los previews se coalescen (solo se envía el
  // último transform) para que la grabación siga al cursor sin backlog.
  const gizmoPump = async () => {
    if (gizmoChannelBusy) return;
    gizmoChannelBusy = true;
    try {
      while (gizmoPersistPayload || (previewUpdatesAvailable && gizmoPreviewPayload)) {
        if (gizmoPersistPayload) {
          const payload = gizmoPersistPayload;
          gizmoPersistPayload = null;
          gizmoPreviewPayload = null;
          try {
            scenesState = await invokeCmd('update_source', { payload });
          } catch (error) {
            console.error('No se pudo guardar la transformación de la fuente:', error);
          }
          continue;
        }
        const payload = gizmoPreviewPayload;
        gizmoPreviewPayload = null;
        try {
          await invokeCmd('preview_source_transform', { payload });
        } catch (error) {
          console.error('No se pudo actualizar la vista de la fuente:', error);
          previewUpdatesAvailable = false;
          gizmoPreviewPayload = null;
        }
      }
    } finally {
      gizmoChannelBusy = false;
    }
  };

  const sendUpdate = (persist) => {
    const snapshot = { ...live };
    const payload = { scene_id: scene.id, source_id: src.id, transform: snapshot };
    if (persist) {
      gizmoPersistPayload = payload;
    } else {
      if (!previewUpdatesAvailable) return;
      gizmoPreviewPayload = payload;
    }
    void gizmoPump();
  };

  const commit = (finalSave) => {
    if (finalSave) void sendUpdate(true);
  };

  box.addEventListener('pointerdown', (ev) => {
    if (ev.button !== 0) return;
    ev.stopPropagation();
    ev.preventDefault();
    mode = ev.target === handle ? 'resize' : 'move';
    startX = ev.clientX;
    startY = ev.clientY;
    dragZoom = previewZoom;
    orig = { ...(src.transform || t) };
    live = { ...orig };
    previewUpdatesAvailable = true;
    gizmoDragActive = true;
    box.setPointerCapture(ev.pointerId);
  });

  box.addEventListener('pointermove', (ev) => {
    if (!mode) return;
    const displayWidth = rect.width * dragZoom;
    const displayHeight = rect.height * dragZoom;
    const dx = (ev.clientX - startX) / displayWidth;
    const dy = (ev.clientY - startY) / displayHeight;
    if (mode === 'move') {
      const x = Math.max(-0.5, Math.min(1.2, orig.x + dx));
      const y = Math.max(-0.5, Math.min(1.2, orig.y + dy));
      const snapX = nearestSnap(x, orig.width, displayWidth);
      const snapY = nearestSnap(y, orig.height, displayHeight);
      live.x = snapX?.value ?? x;
      live.y = snapY?.value ?? y;
      box.style.left = rect.left + live.x * rect.width + 'px';
      box.style.top = rect.top + live.y * rect.height + 'px';
      box.classList.toggle('gizmo-snapped', !!snapX || !!snapY);
    } else {
      const aspect = getSourceAspectInCanvas(src) || orig.width / orig.height;
      const baseHeight = Math.max(0.08, orig.height);
      const baseWidth = baseHeight * aspect;
      const rawScale = Math.abs(dx) >= Math.abs(dy)
        ? (orig.width + dx) / baseWidth
        : (orig.height + dy) / baseHeight;
      const minScale = Math.max(0.08 / baseWidth, 0.08 / baseHeight);
      const maxScale = Math.min(2 / baseWidth, 2 / baseHeight);
      let scale = Math.max(minScale, Math.min(maxScale, rawScale));
      const resizeSnaps = [
        {
          scale: (1 - orig.x) / baseWidth,
          distance: Math.abs((1 - orig.x) - baseWidth * scale) * displayWidth,
        },
        {
          scale: (1 - orig.y) / baseHeight,
          distance: Math.abs((1 - orig.y) - baseHeight * scale) * displayHeight,
        },
      ]
        .filter((snap) => snap.scale >= minScale && snap.scale <= maxScale && snap.distance <= snapTolerance)
        .sort((a, b) => a.distance - b.distance);
      if (resizeSnaps.length) scale = resizeSnaps[0].scale;
      live.width = baseWidth * scale;
      live.height = baseHeight * scale;
      box.style.width = live.width * rect.width + 'px';
      box.style.height = live.height * rect.height + 'px';
      box.classList.toggle('gizmo-snapped', resizeSnaps.length > 0);
    }
    src.transform = { ...live };
    sendUpdate(false);
  });

  const endDrag = () => {
    if (!mode) return;
    mode = null;
    gizmoDragActive = false;
    box.classList.remove('gizmo-snapped');
    commit(true);
    renderGizmo();
  };
  box.addEventListener('pointerup', endDrag);
  box.addEventListener('pointercancel', endDrag);

  layer.appendChild(box);
}

if (typeof ResizeObserver !== 'undefined') {
  const previewResizeObserver = new ResizeObserver(() => updatePreviewLayout());
  previewResizeObserver.observe($('previewContainer'));
}
window.addEventListener('resize', updatePreviewLayout);

// Preview zoom controls & drag-pan
$('btnZoomIn').onclick = () => setPreviewZoom(previewZoom * 1.25);
$('btnZoomOut').onclick = () => setPreviewZoom(previewZoom / 1.25);
$('btnZoomFit').onclick = resetPreviewZoom;

(function setupPreviewPan() {
  const container = $('previewContainer');
  if (!container) return;
  let panStart = null;
  container.addEventListener('pointerdown', (ev) => {
    if (ev.button !== 0) return;
    if (ev.target.closest('.gizmo-box') || ev.target.closest('.preview-zoom-bar')) return;
    panStart = { x: ev.clientX, y: ev.clientY, panX: previewPan.x, panY: previewPan.y };
    container.classList.add('panning');
    container.setPointerCapture(ev.pointerId);
  });
  container.addEventListener('pointermove', (ev) => {
    if (!panStart) return;
    previewPan.x = panStart.panX + (ev.clientX - panStart.x);
    previewPan.y = panStart.panY + (ev.clientY - panStart.y);
    applyPreviewZoom();
  });
  const endPan = () => {
    if (!panStart) return;
    panStart = null;
    container.classList.remove('panning');
  };
  container.addEventListener('pointerup', endPan);
  container.addEventListener('pointercancel', endPan);
  container.addEventListener(
    'wheel',
    (ev) => {
      if (!ev.ctrlKey && !ev.metaKey) return;
      ev.preventDefault();
      const rect = container.getBoundingClientRect();
      setPreviewZoom(
        previewZoom * (ev.deltaY < 0 ? 1.15 : 1 / 1.15),
        ev.clientX - rect.left,
        ev.clientY - rect.top,
      );
    },
    { passive: false },
  );
})();

// ============================================================
// Preview Renderer (Zero-leak, ETag-cached, Backpressure-safe)
// ============================================================

function syncPreviewStatus() {
  const scene = currentScene();
  const hasEnabled = !!scene && scene.sources.some((s) => s.enabled);
  const overlay = $('previewOverlay');

  if (!hasEnabled) {
    previewWanted = false;
    overlay.classList.remove('hidden');
    overlay.textContent = 'Sin fuentes activas en la escena';
    return;
  }

  previewWanted = true;
  const active = currentSource();
  if (
    active &&
    active.kind === 'window_capture' &&
    active.enabled &&
    !(scenesState.portal_active_sources || []).includes(active.id)
  ) {
    overlay.classList.remove('hidden');
    overlay.textContent = 'Ventana pendiente de selección';
  }
}

async function drawBlobToCanvas(blob, canvas = $('previewCanvas'), refreshLayout = true) {
  if (!canvas) return;
  const ctx = canvas.getContext('2d');
  if (typeof createImageBitmap === 'function') {
    const bitmap = await createImageBitmap(blob);
    try {
      if (canvas.width !== bitmap.width || canvas.height !== bitmap.height) {
        canvas.width = bitmap.width;
        canvas.height = bitmap.height;
        if (refreshLayout) updatePreviewLayout();
      }
      ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    } finally {
      bitmap.close();
    }
  } else {
    const url = URL.createObjectURL(blob);
    try {
      const im = await new Promise((resolve, reject) => {
        const image = new Image();
        image.onload = () => resolve(image);
        image.onerror = reject;
        image.src = url;
      });
      const w = im.naturalWidth || 1280;
      const h = im.naturalHeight || 720;
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
        if (refreshLayout) updatePreviewLayout();
      }
      ctx.drawImage(im, 0, 0, canvas.width, canvas.height);
    } finally {
      URL.revokeObjectURL(url);
    }
  }
}

async function drawBase64ToCanvas(b64) {
  const res = await fetch('data:image/jpeg;base64,' + b64);
  const blob = await res.blob();
  await drawBlobToCanvas(blob);
}

let previewStarted = false;
async function startPreviewLoop() {
  if (previewStarted) return;
  previewStarted = true;
  if (hasTauri) {
    try {
      previewPort = await invokeCmd('get_preview_port');
    } catch (_) {}
  }

  const overlay = $('previewOverlay');
  let lastEtag = null;
  let lastWorkspaceEtag = null;
  let lastWorkspaceFetchAt = 0;
  let workspaceFetchPending = false;
  let workspaceUnavailable = false;
  let okOnce = false;

  async function refreshWorkspacePreview(now) {
    const minInterval = gizmoDragActive ? 33 : 120;
    if (workspaceFetchPending || now - lastWorkspaceFetchAt < minInterval) return;
    lastWorkspaceFetchAt = now;
    workspaceFetchPending = true;
    try {
      const headers = lastWorkspaceEtag ? { 'If-None-Match': lastWorkspaceEtag } : {};
      const res = await fetch(`http://127.0.0.1:${previewPort}/workspace.jpg`, {
        cache: 'no-store',
        headers,
      });
      if (res.status === 304) {
        workspaceUnavailable = false;
        return;
      }
      if (!res.ok) throw new Error(`HTTP ${res.status}`);

      lastWorkspaceEtag = res.headers.get('ETag');
      const rect = res.headers.get('X-Stage-Rect')?.split(',').map(Number);
      if (rect?.length === 4 && rect.every(Number.isFinite)) previewStageRect = rect;
      const blob = await res.blob();
      await drawBlobToCanvas(blob, $('previewWorkspaceCanvas'), false);
      workspacePreviewAvailable = true;
      workspaceUnavailable = false;
      updatePreviewLayout();
    } catch (error) {
      if (!workspaceUnavailable) {
        console.warn('No se pudo actualizar la vista de desbordamiento:', error);
      }
      workspaceUnavailable = true;
    } finally {
      workspaceFetchPending = false;
    }
  }

  async function loop() {
    while (true) {
      const fps = Math.min(60, Math.max(1, lastConfig?.encoding?.capture_fps || 60));
      const frameMs = Math.round(1000 / fps);
      const started = performance.now();

      if (previewWanted && !document.hidden) {
        void refreshWorkspacePreview(started);
        let drawn = false;
        try {
          const headers = lastEtag ? { 'If-None-Match': lastEtag } : {};
          const res = await fetch(`http://127.0.0.1:${previewPort}/preview.jpg`, {
            cache: 'no-store',
            headers,
          });
          if (res.status === 304) {
            drawn = true;
          } else if (res.ok) {
            lastEtag = res.headers.get('ETag');
            const blob = await res.blob();
            if (previewWanted) {
              await drawBlobToCanvas(blob);
              overlay.classList.add('hidden');
              okOnce = true;
              drawn = true;
            }
          }
        } catch (_) {}

        if (!drawn && hasTauri) {
          try {
            const b64 = await invokeCmd('get_preview_frame');
            await drawBase64ToCanvas(b64);
            overlay.classList.add('hidden');
            okOnce = true;
            drawn = true;
          } catch (_) {}
        }

        if (!drawn && !okOnce) {
          overlay.classList.remove('hidden');
          overlay.textContent = 'Iniciando captura…';
        }
      }

      const elapsed = performance.now() - started;
      const wait = Math.max(16, frameMs - elapsed);
      await new Promise((r) => setTimeout(r, wait));
    }
  }

  loop();
}

// ============================================================
// Event Wiring & Modals & Context Menu
// ============================================================

async function addSourceOfKind(kind) {
  const scene = currentScene();
  if (!scene) return alert('No hay escena activa');
  let settings = {};
  if (kind === 'camera' && cameraDevices.length) {
    settings.device = cameraDevices[0].id;
  } else if (kind === 'text') {
    settings.text = 'Pingulive Studio';
    settings.font_size = 48;
    settings.color = '#ffffff';
  } else if (kind === 'color') {
    settings.color = '#1d2230';
  } else if (kind === 'browser') {
    settings.url = 'https://www.twitch.tv';
  }
  try {
    scenesState = await invokeCmd('add_source', {
      payload: { scene_id: scene.id, name: '', kind, settings },
    });
    selectedSceneId = scenesState.active_scene_id;
    selectedSourceId = scenesState.active_source_id;
    renderScenes();
    renderSources();
    syncPreviewStatus();

    if (kind === 'window_capture' && windowPicker.mode === 'portal') {
      const updated = currentScene();
      const added = updated?.sources.find((s) => s.id === selectedSourceId);
      if (updated && added) await triggerPortalCapture('select_window_capture', updated, added);
    }
  } catch (e) {
    alert(e.message || e);
  }
}

async function triggerPortalCapture(cmd, scene, source) {
  const msgEl = cmd === 'select_window_capture' ? $('windowTargetMsg') : $('targetMsg');
  msgEl.textContent = 'Abriendo selector de captura…';
  try {
    scenesState = await invokeCmd(cmd, {
      payload: { scene_id: scene.id, source_id: source.id },
    });
    renderScenes();
    renderSources();
    syncPreviewStatus();
  } catch (e) {
    msgEl.textContent = 'Error: ' + (e.message || e);
  }
}

function hideContextMenu() {
  const m = $('contextMenu');
  if (!m) return;
  m.style.display = 'none';
  m.setAttribute('aria-hidden', 'true');
  contextMenuAnchor?.setAttribute('aria-expanded', 'false');
  contextMenuAnchor = null;
}

function restoreFocus(target) {
  if (
    target instanceof HTMLElement &&
    target.isConnected &&
    !target.closest('[hidden], [inert], [aria-hidden="true"]') &&
    target.getClientRects().length
  ) {
    target.focus();
  }
}

function hideContextMenuAndRestoreFocus() {
  const target = contextMenuReturnFocus;
  contextMenuReturnFocus = null;
  hideContextMenu();
  restoreFocus(target);
}

function showContextMenu(x, y, items, returnFocus = document.activeElement) {
  const m = $('contextMenu');
  if (!m) return;
  m.innerHTML = '';
  contextMenuReturnFocus = returnFocus instanceof HTMLElement ? returnFocus : null;
  contextMenuAnchor = contextMenuReturnFocus?.hasAttribute('aria-haspopup')
    ? contextMenuReturnFocus
    : null;
  contextMenuAnchor?.setAttribute('aria-expanded', 'true');
  for (const it of items) {
    const el = document.createElement('button');
    el.type = 'button';
    el.className = 'ctx-item' + (it.danger ? ' ctx-danger' : '');
    el.setAttribute('role', 'menuitem');
    el.tabIndex = -1;
    el.textContent = it.label;
    el.onclick = (ev) => {
      ev.stopPropagation();
      hideContextMenuAndRestoreFocus();
      it.action();
    };
    m.appendChild(el);
  }
  m.setAttribute('aria-hidden', 'false');
  m.style.display = 'block';
  const maxX = window.innerWidth - 205;
  const maxY = window.innerHeight - items.length * 34 - 16;
  m.style.left = Math.max(8, Math.min(x, maxX)) + 'px';
  m.style.top = Math.max(8, Math.min(y, maxY)) + 'px';
  m.querySelector('[role="menuitem"]')?.focus();
}

function getModalFocusableElements(modal) {
  return [...modal.querySelectorAll(
    'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
  )].filter((element) => element.getClientRects().length > 0);
}

function openModal(id, initialFocusSelector, returnFocusOverride = null) {
  const modal = $(id);
  if (!modal) return;
  if (activeModal && activeModal !== modal) closeModal(activeModal, false);

  let returnTarget = returnFocusOverride || document.activeElement;
  const menu = returnTarget.closest?.('.menu-dropdown');
  if (menu) returnTarget = document.getElementById(menu.getAttribute('aria-labelledby'));
  modalReturnFocus = returnTarget instanceof HTMLElement ? returnTarget : null;
  activeModal = modal;
  modal.style.display = 'block';
  modal.setAttribute('aria-hidden', 'false');
  $('modalBackdrop').style.display = 'block';
  $('modalBackdrop').setAttribute('aria-hidden', 'false');
  const app = document.querySelector('.app');
  if (app) {
    app.inert = true;
    app.setAttribute('aria-hidden', 'true');
  }

  const focusTarget =
    (initialFocusSelector && modal.querySelector(initialFocusSelector)) ||
    getModalFocusableElements(modal)[0] ||
    modal;
  focusTarget.focus();
}

function closeModal(modal, shouldRestoreFocus = true) {
  if (!modal) return;
  modal.style.display = 'none';
  modal.setAttribute('aria-hidden', 'true');
  if (activeModal !== modal) return;

  activeModal = null;
  $('modalBackdrop').style.display = 'none';
  $('modalBackdrop').setAttribute('aria-hidden', 'true');
  const app = document.querySelector('.app');
  if (app) {
    app.inert = false;
    app.removeAttribute('aria-hidden');
  }
  const target = modalReturnFocus;
  modalReturnFocus = null;
  if (shouldRestoreFocus) restoreFocus(target);
}

function closeActiveModal() {
  if (activeModal) closeModal(activeModal);
}

const RES_PRESET_VALUES = [
  '3840x2160',
  '2560x1440',
  '1920x1080',
  '1600x900',
  '1366x768',
  '1280x720',
  '854x480',
];

function currentResolutionValue() {
  if ($('encResSelect')?.value === '__custom') {
    return $('encResCustom')?.value.trim() || '';
  }
  return $('encResSelect')?.value || '';
}

function syncResolutionSelect(resolution) {
  const sel = $('encResSelect');
  const wrap = $('encResCustomWrap');
  const custom = $('encResCustom');
  if (!sel) return;
  const res = (resolution || '').trim();
  if (RES_PRESET_VALUES.includes(res)) {
    sel.value = res;
    if (wrap) wrap.style.display = 'none';
  } else {
    sel.value = '__custom';
    if (wrap) wrap.style.display = '';
    if (custom) custom.value = res;
  }
}

function activateSettingsTab(name) {
  document.querySelectorAll('#settingsModal .settings-tab').forEach((b) => {
    const on = b.dataset.tab === name;
    b.classList.toggle('active', on);
    b.setAttribute('aria-selected', String(on));
  });
  document.querySelectorAll('#settingsModal .settings-page').forEach((p) => {
    p.classList.toggle('active', p.id === 'tab-' + name);
  });
  if (name === 'agents') void loadAgentApiInfo();
}

function renderAgentApiInfo(info) {
  $('agentApiEnabled').checked = info.enabled;
  $('agentApiEndpoint').value = info.endpoint;
  $('agentApiToken').value = info.token;
  $('btnCopyAgentConnection').disabled = !info.enabled || !info.token;
  $('btnRotateAgentToken').disabled = !info.enabled;
  const status = $('agentApiStatus');
  status.classList.toggle('active', info.enabled);
  status.classList.remove('error');
  status.textContent = info.enabled
    ? 'API activa solo en este equipo. Usa MCP Streamable HTTP y envía el token como Authorization: Bearer.'
    : 'La API está desactivada. Al activarla se generará un token.';
}

async function loadAgentApiInfo() {
  const status = $('agentApiStatus');
  status.classList.remove('error');
  status.textContent = 'Cargando conexión…';
  try {
    renderAgentApiInfo(await invokeCmd('get_agent_api_info'));
  } catch (error) {
    status.classList.add('error');
    status.textContent = 'No se pudo consultar la API: ' + (error?.message || String(error));
  }
}

function openSettings() {
  hideContextMenu();
  activateSettingsTab('general');
  openModal('settingsModal', '#inputKind');
}
function closeSettings() {
  closeModal($('settingsModal'));
}
function openAbout() {
  hideContextMenu();
  openModal('aboutModal', '#btnCloseAbout');
}
function closeAbout() {
  closeModal($('aboutModal'));
}
function openSourceProperties(scene, source) {
  selectedSceneId = scene.id;
  selectedSourceId = source.id;
  renderSources();
  const returnTarget = [...$('sourceList').querySelectorAll('.source-select')]
    .find((button) => button.dataset.sourceId === source.id);
  openModal('sourcePropertiesModal', '#btnCloseSourceProperties', returnTarget);
}
function closeSourceProperties() {
  closeModal($('sourcePropertiesModal'));
}
function menuItems(menu) {
  return [...menu.querySelectorAll('[role="menuitem"]:not(:disabled)')];
}
function focusMenuItem(menu, direction = 1) {
  const items = menuItems(menu);
  if (!items.length) return;
  const activeIndex = items.indexOf(document.activeElement);
  const index = activeIndex < 0
    ? (direction < 0 ? items.length - 1 : 0)
    : (activeIndex + direction + items.length) % items.length;
  items[index].focus();
}
function closeMenus(returnFocus = false) {
  const activeMenu = document.activeElement.closest?.('.menu-dropdown');
  let returnTarget = null;
  if (returnFocus && activeMenu) {
    returnTarget = document.getElementById(activeMenu.getAttribute('aria-labelledby'));
  }
  document.querySelectorAll('.menu-dropdown').forEach((d) => (d.hidden = true));
  document.querySelectorAll('.menu-trigger').forEach((t) => t.setAttribute('aria-expanded', 'false'));
  if (returnFocus) restoreFocus(returnTarget);
}
function currentTauriWindow() {
  const win = window.__TAURI__?.window?.getCurrentWindow?.();
  if (!win) throw new Error('Solo disponible en la aplicación de escritorio.');
  return win;
}

$('btnStart').onclick = toggleStreamAction;
$('btnStop').onclick = toggleStreamAction;
$('btnQuickStream').onclick = toggleStreamAction;
$('btnRefresh').onclick = refreshStatus;
$('btnSave').onclick = saveConfig;

$('btnRecord').onclick = async () => {
  const btn = $('btnRecord');
  btn.disabled = true;
  try {
    const cmd = btn.dataset.running === 'true' ? 'stop_recording' : 'start_recording';
    updateRecordingUI(await invokeCmd(cmd));
  } catch (e) {
    $('recordingStatus').classList.add('error');
    $('recordingStatus').textContent = 'Error de grabación: ' + (e.message || e);
  } finally {
    btn.disabled = false;
  }
};

$('btnPickRecDir').onclick = async () => {
  const btn = $('btnPickRecDir');
  const msg = $('recDirMsg');
  btn.disabled = true;
  msg.textContent = '';
  try {
    const chosen = await invokeCmd('choose_recordings_folder');
    if (chosen) {
      $('recDirInput').value = chosen;
      lastConfig = lastConfig || {};
      lastConfig.recordings_dir = chosen;
    }
  } catch (e) {
    msg.textContent = 'Error: ' + (e?.message || String(e));
  } finally {
    btn.disabled = false;
  }
};

$('btnOpenRecDir').onclick = async () => {
  const msg = $('recDirMsg');
  msg.textContent = '';
  try {
    await invokeCmd('open_recordings_folder');
  } catch (e) {
    msg.textContent = 'Error: ' + (e?.message || String(e));
  }
};
$('btnOpenSettings').onclick = openSettings;
$('btnCloseSettings').onclick = closeSettings;
$('btnCancelSettings').onclick = closeSettings;
document.querySelectorAll('#settingsModal .settings-tab').forEach((b) => {
  b.addEventListener('click', () => activateSettingsTab(b.dataset.tab));
});
$('agentApiEnabled').addEventListener('change', async (event) => {
  const checkbox = event.currentTarget;
  const requestedValue = checkbox.checked;
  checkbox.disabled = true;
  $('agentApiStatus').textContent = 'Actualizando API…';
  try {
    renderAgentApiInfo(await invokeCmd('set_agent_api_enabled', { enabled: requestedValue }));
  } catch (error) {
    checkbox.checked = !requestedValue;
    $('agentApiStatus').classList.add('error');
    $('agentApiStatus').textContent = 'No se pudo cambiar la API: ' + (error?.message || String(error));
  } finally {
    checkbox.disabled = false;
  }
});
$('btnCopyAgentConnection').onclick = async () => {
  const endpoint = $('agentApiEndpoint').value;
  const token = $('agentApiToken').value;
  try {
    await navigator.clipboard.writeText(
      `MCP endpoint: ${endpoint}\nAuthorization: Bearer ${token}`
    );
    $('agentApiStatus').classList.remove('error');
    $('agentApiStatus').textContent = 'Datos de conexión copiados.';
  } catch (error) {
    $('agentApiStatus').classList.add('error');
    $('agentApiStatus').textContent = 'No se pudo copiar: ' + (error?.message || String(error));
  }
};
$('btnRotateAgentToken').onclick = async () => {
  if (!window.confirm('Renovar el token desconectará los agentes que usan el token actual. ¿Continuar?')) {
    return;
  }
  const button = $('btnRotateAgentToken');
  button.disabled = true;
  try {
    renderAgentApiInfo(await invokeCmd('rotate_agent_api_token'));
  } catch (error) {
    $('agentApiStatus').classList.add('error');
    $('agentApiStatus').textContent = 'No se pudo renovar el token: ' + (error?.message || String(error));
  } finally {
    button.disabled = false;
  }
};
$('encResSelect')?.addEventListener('change', () => {
  const wrap = $('encResCustomWrap');
  if (wrap) wrap.style.display = $('encResSelect').value === '__custom' ? '' : 'none';
  updatePreviewOutputLabel();
});
$('encResCustom')?.addEventListener('input', updatePreviewOutputLabel);
$('btnCloseAbout').onclick = closeAbout;
$('btnCloseSourceProperties').onclick = closeSourceProperties;
$('modalBackdrop').onclick = () => {
  closeActiveModal();
};

document.addEventListener('click', (ev) => {
  hideContextMenu();
  const p = $('outputPanel');
  const outputMenuItem = ev.target.closest('.menu-item')?.dataset.menuAction === 'live-output';
  const outputMenuTrigger = !!ev.target.closest('#menuWindows');
  if (p && !p.contains(ev.target) && !outputMenuItem && !outputMenuTrigger) p.classList.remove('open');
  if (!$('menubar').contains(ev.target)) closeMenus();
});
document.addEventListener('keydown', (e) => {
  if (activeModal) {
    if (e.key === 'Escape') {
      e.preventDefault();
      closeActiveModal();
      return;
    }
    if (e.key === 'Tab') {
      const focusable = getModalFocusableElements(activeModal);
      if (!focusable.length) {
        e.preventDefault();
        activeModal.focus();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (e.shiftKey && (document.activeElement === first || !activeModal.contains(document.activeElement))) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && (document.activeElement === last || !activeModal.contains(document.activeElement))) {
        e.preventDefault();
        first.focus();
      }
    }
    return;
  }

  const contextMenu = $('contextMenu');
  if (contextMenu?.style.display === 'block') {
    const items = menuItems(contextMenu);
    if (e.key === 'Escape') {
      e.preventDefault();
      hideContextMenuAndRestoreFocus();
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      focusMenuItem(contextMenu, e.key === 'ArrowDown' ? 1 : -1);
    } else if (e.key === 'Home' || e.key === 'End') {
      e.preventDefault();
      items[e.key === 'Home' ? 0 : items.length - 1]?.focus();
    } else if (e.key === 'Tab') {
      hideContextMenuAndRestoreFocus();
    }
    return;
  }

  const activeMenuItem = e.target.closest?.('.menu-dropdown [role="menuitem"]');
  if (activeMenuItem) {
    const menu = activeMenuItem.closest('.menu-dropdown');
    const items = menuItems(menu);
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      focusMenuItem(menu, e.key === 'ArrowDown' ? 1 : -1);
      return;
    }
    if (e.key === 'Home' || e.key === 'End') {
      e.preventDefault();
      items[e.key === 'Home' ? 0 : items.length - 1]?.focus();
      return;
    }
  }

  const trigger = e.target.closest?.('.menu-trigger');
  if (trigger && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
    e.preventDefault();
    const menu = trigger.parentElement.querySelector('.menu-dropdown');
    if (menu.hidden) {
      closeMenus();
      menu.hidden = false;
      trigger.setAttribute('aria-expanded', 'true');
    }
    focusMenuItem(menu, e.key === 'ArrowUp' ? -1 : 1);
    return;
  }
  if (e.key === 'Escape') {
    hideContextMenuAndRestoreFocus();
    closeMenus(true);
    $('outputPanel')?.classList.remove('open');
  }
});

$('menubar').addEventListener('click', async (event) => {
  const trigger = event.target.closest('.menu-trigger');
  if (trigger) {
    const dropdown = trigger.parentElement.querySelector('.menu-dropdown');
    const shouldOpen = dropdown.hidden;
    closeMenus();
    dropdown.hidden = !shouldOpen;
    trigger.setAttribute('aria-expanded', String(shouldOpen));
    if (shouldOpen) focusMenuItem(dropdown);
    return;
  }
  const item = event.target.closest('.menu-item');
  if (!item) return;
  closeMenus(true);
  try {
    switch (item.dataset.menuAction) {
      case 'record':
        $('btnRecord').click();
        break;
      case 'open-recordings':
        await invokeCmd('open_recordings_folder');
        break;
      case 'settings':
        openSettings();
        break;
      case 'refresh-devices':
        await loadDevices();
        await refreshGpuBadge();
        break;
      case 'live-output':
        $('outputPanel').classList.toggle('open');
        break;
      case 'minimize':
        await currentTauriWindow().minimize();
        break;
      case 'fullscreen': {
        const win = currentTauriWindow();
        await win.setFullscreen(!(await win.isFullscreen()));
        break;
      }
      case 'reset-layout':
        ['pingulive-dock-height', 'pingulive-col-0', 'pingulive-col-1', 'pingulive-col-2'].forEach(
          (k) => localStorage.removeItem(k)
        );
        window.location.reload();
        break;
      case 'about':
        openAbout();
        break;
      case 'exit':
        await currentTauriWindow().close();
        break;
    }
  } catch (e) {
    alert(e.message || e);
  }
});

// Scenes buttons
$('btnAddScene').onclick = async () => {
  const name = prompt('Nombre de la escena:', 'Escena ' + (scenesState.scenes.length + 1));
  if (name === null) return;
  try {
    scenesState = await invokeCmd('add_scene', { payload: { name } });
    selectedSceneId = scenesState.active_scene_id;
    selectedSourceId = scenesState.active_source_id;
    renderScenes();
    renderSources();
    syncPreviewStatus();
  } catch (e) {
    alert(e.message || e);
  }
};
$('btnRenameScene').onclick = () => {
  const scene = currentScene();
  if (scene) renameScenePrompt(scene);
};
$('btnDelScene').onclick = () => {
  const scene = currentScene();
  if (scene) deleteScene(scene.id);
};
$('transitionSelect').onchange = async () => {
  try {
    lastConfig = await invokeCmd('update_config', {
      payload: { transition: $('transitionSelect').value },
    });
  } catch (e) {
    console.error(e);
  }
};

// Sources buttons
$('btnAddSource').onclick = (event) => {
  event.stopPropagation();
  const bounds = $('btnAddSource').getBoundingClientRect();
  const sourceItems = [
    { label: '🖥 Captura de pantalla / monitor', action: () => addSourceOfKind('screen_capture') },
  ];
  if (windowPicker.mode !== 'unsupported') {
    sourceItems.push({ label: '🪟 Captura de ventana', action: () => addSourceOfKind('window_capture') });
  }
  sourceItems.push(
    { label: '📷 Cámara web / Capturadora', action: () => addSourceOfKind('camera') },
    { label: '🖼 Imagen / Logo', action: () => addSourceOfKind('image') },
    { label: '🎬 Vídeo / Media en bucle', action: () => addSourceOfKind('media') },
    { label: '🔤 Texto / Banner', action: () => addSourceOfKind('text') },
    { label: '🌐 Navegador / Página web', action: () => addSourceOfKind('browser') },
    { label: '🎨 Fondo sólido / Barras', action: () => addSourceOfKind('color') },
  );
  showContextMenu(bounds.left, bounds.bottom + 4, sourceItems, $('btnAddSource'));
};

$('btnDelSource').onclick = () => {
  const scene = currentScene();
  if (!scene || !selectedSourceId) return alert('Selecciona una fuente para eliminar');
  deleteSource(scene.id, selectedSourceId);
};

async function moveSelectedSource(delta) {
  const scene = currentScene();
  if (!scene || !selectedSourceId) return;
  try {
    scenesState = await invokeCmd('move_source', {
      payload: { scene_id: scene.id, source_id: selectedSourceId, delta },
    });
    renderSources();
  } catch (_) {}
}
// Note: source list is reversed visually (top of list = last in array = highest z-order)
$('btnMoveSourceUp').onclick = () => moveSelectedSource(1);
$('btnMoveSourceDown').onclick = () => moveSelectedSource(-1);

// Source properties & transform controls
$('propOpacity').oninput = () => {
  $('propOpacityVal').textContent = $('propOpacity').value + '%';
};
$('propOpacity').onchange = () => {
  const scene = currentScene();
  const src = currentSource();
  if (scene && src) {
    applyTransformPreset(scene, src, { opacity: Number($('propOpacity').value) / 100 });
  }
};
$('propFitMode').onchange = () => {
  const scene = currentScene();
  const src = currentSource();
  if (scene && src) {
    applyTransformPreset(scene, src, { fit_mode: $('propFitMode').value });
  }
};
$('btnPresetFull').onclick = () => {
  const scene = currentScene();
  const src = currentSource();
  if (scene && src) {
    applyTransformPreset(scene, src, {
      x: 0, y: 0, width: 1, height: 1, fit_mode: 'contain',
    });
  }
};
$('btnPresetPipBr').onclick = () => {
  const scene = currentScene();
  const src = currentSource();
  if (scene && src) applyTransformPreset(scene, src, { x: 0.72, y: 0.68, width: 0.25, height: 0.28 });
};
$('btnPresetPipTr').onclick = () => {
  const scene = currentScene();
  const src = currentSource();
  if (scene && src) applyTransformPreset(scene, src, { x: 0.72, y: 0.04, width: 0.25, height: 0.28 });
};

$('btnApplyTarget').onclick = async () => {
  const targetId = $('captureTargetSelect')?.value;
  const scene = currentScene();
  const src = currentSource();
  if (!targetId || !scene || !src || src.kind !== 'screen_capture') return;
  $('targetMsg').textContent = 'Aplicando monitor…';
  try {
    const target = await invokeCmd('set_capture_target', {
      payload: { target_id: targetId, scene_id: scene.id, source_id: src.id },
    });
    await loadScenes();
    $('targetMsg').textContent = scenesState.portal_active_sources?.includes(src.id)
      ? 'Captura de monitor activa.'
      : 'Monitor: ' + target.id;
  } catch (e) {
    $('targetMsg').textContent = 'Error: ' + (e.message || e);
  }
};

$('btnSelectWindow').onclick = async () => {
  const scene = currentScene();
  const src = currentSource();
  if (!scene || !src || src.kind !== 'window_capture') return;
  if (windowPicker.mode === 'unsupported') return;
  if (windowPicker.mode === 'list') {
    try {
      windowPicker = (await invokeCmd('get_window_picker')) || windowPicker;
      updateSourceProps();
    } catch (_) {}
    return;
  }
  await triggerPortalCapture('select_window_capture', scene, src);
};

$('btnApplyWindow').onclick = async () => {
  const scene = currentScene();
  const src = currentSource();
  if (!scene || !src || src.kind !== 'window_capture') return;
  const title = $('windowSelect')?.value;
  if (!title) {
    $('windowListMsg').textContent = 'Elige una ventana primero.';
    return;
  }
  try {
    await saveSourcePatch(scene, src, {
      settings: { ...(src.settings || {}), device: title },
    });
    $('windowListMsg').textContent = 'Iniciando captura…';
    try {
      scenesState = await invokeCmd('select_window_capture', {
        payload: { scene_id: scene.id, source_id: src.id },
      });
      renderScenes();
      renderSources();
      syncPreviewStatus();
    } catch (e) {
      $('windowListMsg').textContent = 'Error: ' + (e.message || e);
    }
  } catch (e) {
    alert(e.message || e);
  }
};

$('btnApplyCamera').onclick = async () => {
  const scene = currentScene();
  const src = currentSource();
  if (!scene || !src) return;
  await saveSourcePatch(scene, src, {
    settings: { ...(src.settings || {}), device: $('cameraDeviceSelect').value },
  });
};

$('btnApplyImage').onclick = async () => {
  const scene = currentScene();
  const src = currentSource();
  if (!scene || !src) return;
  await saveSourcePatch(scene, src, {
    settings: { ...(src.settings || {}), path: $('imagePathInput').value.trim() },
  });
};

$('btnApplyMedia').onclick = async () => {
  const scene = currentScene();
  const src = currentSource();
  if (!scene || !src) return;
  await saveSourcePatch(scene, src, {
    settings: {
      ...(src.settings || {}),
      path: $('mediaPathInput').value.trim(),
      loop_media: $('mediaLoopCheck').checked,
    },
  });
};

$('btnApplyText').onclick = async () => {
  const scene = currentScene();
  const src = currentSource();
  if (!scene || !src) return;
  await saveSourcePatch(scene, src, {
    settings: {
      ...(src.settings || {}),
      text: $('textContentInput').value,
      font_size: Number.parseInt($('textFontSizeInput').value || '48', 10),
      color: $('textColorInput').value,
      bg_color: $('textBgInput').value.trim() || null,
    },
  });
};

$('btnApplyColor').onclick = async () => {
  const scene = currentScene();
  const src = currentSource();
  if (!scene || !src) return;
  await saveSourcePatch(scene, src, {
    settings: { ...(src.settings || {}), color: $('colorPickerInput').value },
  });
};

$('btnApplyBrowser').onclick = async () => {
  const scene = currentScene();
  const src = currentSource();
  if (!scene || !src) return;
  await saveSourcePatch(scene, src, {
    settings: { ...(src.settings || {}), url: $('browserUrlInput').value.trim() },
  });
};

$('btnApplyTestBars').onclick = async () => {
  const scene = currentScene();
  const src = currentSource();
  if (!scene || !src) return;
  await saveSourcePatch(scene, src, {
    settings: { ...(src.settings || {}), color: 'test' },
  });
};

// Audio mixer events
$('btnRefreshAudio').onclick = loadDevices;
setupVerticalFader('desktop');
setupVerticalFader('mic');

$('btnDesktopMenu').onclick = (ev) => {
  ev.stopPropagation();
  openChannelDeviceMenu('desktop', $('btnDesktopMenu'));
};
$('btnMicMenu').onclick = (ev) => {
  ev.stopPropagation();
  openChannelDeviceMenu('mic', $('btnMicMenu'));
};

$('btnDesktopMute').onclick = () => {
  audioState.desktop.muted = !audioState.desktop.muted;
  updateChannelVisual('desktop');
  pushAudioUpdate(true);
};
$('btnMicMute').onclick = () => {
  audioState.mic.muted = !audioState.mic.muted;
  updateChannelVisual('mic');
  pushAudioUpdate(true);
};
$('btnDesktopMonitor').onclick = () => {
  audioState.desktop.monitoring = !audioState.desktop.monitoring;
  updateChannelVisual('desktop');
  pushAudioUpdate(true);
};
$('btnMicMonitor').onclick = () => {
  audioState.mic.monitoring = !audioState.mic.monitoring;
  updateChannelVisual('mic');
  pushAudioUpdate(true);
};

// ============================================================
// Resizable Splitters
// ============================================================

const mainCard = document.querySelector('.main-card');
const dock = $('dock');
const dockPanels = dock.querySelectorAll('.dock-panel');
let dockHeight = Number(localStorage.getItem('pingulive-dock-height')) || 270;
const colWidths = [0, 1, 2].map((i) => {
  const v = Number(localStorage.getItem('pingulive-col-' + i));
  return Number.isFinite(v) && v >= 130 ? v : null;
});

function setDockHeight(height) {
  const maxHeight = Math.max(210, mainCard.clientHeight - 200);
  dockHeight = Math.min(maxHeight, Math.max(210, height));
  mainCard.style.setProperty('--dock-height', dockHeight + 'px');
  renderGizmo();
}

function updateDockColumns() {
  const defaults = ['minmax(150px, 0.9fr)', 'minmax(230px, 1.5fr)', 'minmax(200px, 1.1fr)'];
  const tracks = colWidths.map((w, i) => (w === null ? defaults[i] : `${Math.round(w)}px`));
  dock.style.gridTemplateColumns = `${tracks[0]} 8px ${tracks[1]} 8px ${tracks[2]} 8px minmax(185px, 0.95fr)`;
}

const splitterRefreshers = [];
function enableSplitter(handle, axis, sign, getValue, setValue, storageKey, getBounds) {
  if (!handle) return;
  const coord = (ev) => (axis === 'x' ? ev.clientX : ev.clientY);
  let startCoord = 0;
  let startVal = 0;
  let dragging = false;

  const updateAria = () => {
    const { min, max } = getBounds();
    handle.setAttribute('aria-valuemin', String(Math.round(min)));
    handle.setAttribute('aria-valuemax', String(Math.round(max)));
    handle.setAttribute('aria-valuenow', String(Math.round(getValue())));
    handle.setAttribute('aria-valuetext', `${Math.round(getValue())} píxeles`);
  };
  splitterRefreshers.push(updateAria);

  const finish = () => {
    if (!dragging) return;
    dragging = false;
    handle.classList.remove('dragging');
    document.body.style.userSelect = '';
    document.body.style.cursor = '';
    localStorage.setItem(storageKey, String(Math.round(getValue())));
    updateAria();
  };

  handle.addEventListener('keydown', (ev) => {
    const movement = axis === 'x'
      ? (ev.key === 'ArrowRight' ? 1 : ev.key === 'ArrowLeft' ? -1 : 0)
      : (ev.key === 'ArrowDown' ? 1 : ev.key === 'ArrowUp' ? -1 : 0);
    if (!movement) return;
    ev.preventDefault();
    const { min, max } = getBounds();
    const step = ev.shiftKey ? 64 : 16;
    const next = Math.max(min, Math.min(max, getValue() + movement * sign * step));
    setValue(next);
    localStorage.setItem(storageKey, String(Math.round(getValue())));
    updateAria();
  });

  handle.addEventListener('pointerdown', (ev) => {
    if (ev.button !== 0) return;
    ev.preventDefault();
    dragging = true;
    startCoord = coord(ev);
    startVal = getValue();
    handle.classList.add('dragging');
    document.body.style.userSelect = 'none';
    document.body.style.cursor = axis === 'x' ? 'col-resize' : 'row-resize';
    handle.setPointerCapture(ev.pointerId);
  });
  handle.addEventListener('pointermove', (ev) => {
    if (dragging) {
      setValue(startVal + (coord(ev) - startCoord) * sign);
      updateAria();
    }
  });
  handle.addEventListener('pointerup', finish);
  handle.addEventListener('pointercancel', finish);
  updateAria();
}

setDockHeight(dockHeight);
updateDockColumns();
enableSplitter(
  $('dockHeightSplitter'),
  'y',
  -1,
  () => dockHeight,
  setDockHeight,
  'pingulive-dock-height',
  () => ({ min: 210, max: Math.max(210, mainCard.clientHeight - 200) })
);
enableSplitter(
  $('dockWidthSplitter'),
  'x',
  1,
  () => colWidths[0] ?? dockPanels[0].getBoundingClientRect().width,
  (w) => {
    colWidths[0] = Math.max(140, Math.min(dock.clientWidth - 520, w));
    updateDockColumns();
  },
  'pingulive-col-0',
  () => ({ min: 140, max: Math.max(140, dock.clientWidth - 520) })
);
enableSplitter(
  $('dockSourcesSplitter'),
  'x',
  1,
  () => colWidths[1] ?? dockPanels[1].getBoundingClientRect().width,
  (w) => {
    colWidths[1] = Math.max(200, Math.min(dock.clientWidth - 460, w));
    updateDockColumns();
  },
  'pingulive-col-1',
  () => ({ min: 200, max: Math.max(200, dock.clientWidth - 460) })
);
enableSplitter(
  $('dockMixerSplitter'),
  'x',
  1,
  () => colWidths[2] ?? dockPanels[2].getBoundingClientRect().width,
  (w) => {
    colWidths[2] = Math.max(180, Math.min(dock.clientWidth - 480, w));
    updateDockColumns();
  },
  'pingulive-col-2',
  () => ({ min: 180, max: Math.max(180, dock.clientWidth - 480) })
);

window.addEventListener('resize', () => {
  setDockHeight(dockHeight);
  renderGizmo();
  splitterRefreshers.forEach((refresh) => refresh());
});

// Boot sequence
(async function init() {
  await loadConfig();
  await Promise.all([loadDevices(), loadScenes(), refreshGpuBadge(), refreshStatus()]);
  startPreviewLoop();
  startAudioMeterLoop();
  setInterval(refreshStatus, 1000);
})();
