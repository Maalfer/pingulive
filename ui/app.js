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
let previewPort = 8787;
let previewWanted = true;
let streamRunning = false;
let streamStartedAt = null;
let recStartedAt = null;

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

    $('pidBadge').textContent = 'ffmpeg: ' + (s.pid || '-');
    $('platforms').innerHTML = s.platforms.map(platformRow).join('');
    $('platforms').querySelectorAll('[data-toggle-platform]').forEach((btn) => {
      btn.onclick = () => togglePlatform(btn.dataset.togglePlatform);
    });

    const quickStream = $('btnQuickStream');
    if (quickStream) {
      quickStream.textContent = s.running ? '■ Detener directo' : '▶ Iniciar directo';
      quickStream.className = s.running ? 'btn danger' : 'btn primary';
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
  const recPill = $('recPill');
  const footerRec = $('footerRecState');

  button.dataset.running = String(recording.running);
  button.textContent = recording.running ? '■ Detener grabación' : '● Iniciar grabación';
  button.className = recording.running ? 'btn active-rec' : 'btn primary';

  const menuRec = document.querySelector('[data-menu-action="record"]');
  if (menuRec) {
    menuRec.textContent = recording.running ? 'Detener grabación' : 'Iniciar grabación';
  }

  recStartedAt = recording.started_at ? new Date(recording.started_at).getTime() : null;
  if (recPill) {
    if (recording.running) {
      recPill.style.display = 'inline-block';
      recPill.className = 'status-pill rec';
      recPill.textContent = recStartedAt
        ? '● REC ' + fmtDuration(Date.now() - recStartedAt)
        : '● REC';
    } else {
      recPill.style.display = 'none';
    }
  }
  if (footerRec) {
    footerRec.textContent = recording.running ? '● Grabando' : '';
  }

  status.classList.toggle('error', !!recording.last_error);
  status.textContent = recording.last_error
    ? 'Error de grabación: ' + recording.last_error
    : recording.running
      ? 'Grabando escena en disco…'
      : recording.output_path
        ? 'Grabación finalizada.'
        : 'Los vídeos se guardarán en Vídeos/Pingulive.';
  path.textContent = recording.output_path
    ? (recording.running ? 'Guardando en: ' : 'Archivo: ') + recording.output_path
    : '';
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
    $('encRes').value = c.encoding.resolution || '1280x720';
    $('encFps').value = c.encoding.fps || 30;
    $('captureFps').value = c.encoding.capture_fps || 60;
    $('transitionMs').value = c.transition_duration_ms || 250;
    $('streamEncoder').value = c.encoding.stream_encoder || 'cpu';
    $('recordingEncoder').value = c.encoding.recording_encoder || 'cpu';
    $('recordingFormat').value = c.encoding.recording_format || 'mp4';
    $('encVbr').value = c.encoding.video_bitrate || '4500k';
    $('encAbr').value = c.encoding.audio_bitrate || '160k';
    $('encPreset').value = c.encoding.preset || 'veryfast';
    $('encFfmpeg').value = c.encoding.ffmpeg_path || 'ffmpeg';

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
        resolution: $('encRes').value.trim() || '1280x720',
        fps: encFps,
        capture_fps: captureFps,
        stream_encoder: $('streamEncoder').value,
        recording_encoder: $('recordingEncoder').value,
        recording_format: $('recordingFormat').value,
        video_bitrate: $('encVbr').value.trim() || '4500k',
        audio_bitrate: $('encAbr').value.trim() || '160k',
        preset: $('encPreset').value.trim() || 'veryfast',
        ffmpeg_path: $('encFfmpeg').value.trim() || 'ffmpeg',
      },
      transition: $('transitionSelect').value,
      transition_duration_ms: Number.parseInt($('transitionMs').value || '250', 10),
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
    $('twKey').value = '';
    $('ytKey').value = '';
    $('xKey').value = '';
    $('twKey').placeholder = c.twitch.stream_key || 'pega tu stream key';
    $('ytKey').placeholder = c.youtube.stream_key || 'pega tu stream key';
    $('xKey').placeholder = c.twitter.stream_key || 'pega tu stream key';
    $('encBadge').textContent = `${c.encoding.resolution} · ${c.encoding.fps} FPS`;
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
    const [targets, cams, audio] = await Promise.all([
      invokeCmd('list_capture_targets'),
      invokeCmd('list_cameras'),
      invokeCmd('list_audio_devices'),
    ]);
    captureTargets = targets || [];
    cameraDevices = cams || [];
    audioDevices = audio || [];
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
  dbLabel.textContent = !ch.enabled || ch.muted ? '-inf dB' : gainToDbText(ch.volume ?? 1.0);

  muteBtn.textContent = ch.muted ? '🔇' : '🔊';
  muteBtn.classList.toggle('muted-on', !!ch.muted);
  monBtn.textContent = '🎧';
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
    if (ev.key !== 'ArrowUp' && ev.key !== 'ArrowDown') return;
    ev.preventDefault();
    const currPos = gainToFader(audioState[key].volume ?? 1.0);
    const nextPos = Math.max(0, Math.min(1, currPos + (ev.key === 'ArrowUp' ? 0.04 : -0.04)));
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
  showContextMenu(rect.left, rect.bottom + 2, items);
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
};

function renderScenes() {
  const list = $('sceneList');
  list.innerHTML = '';
  const activeId = selectedSceneId || scenesState.active_scene_id;
  for (const scene of scenesState.scenes) {
    const el = document.createElement('div');
    el.className = 'dock-item' + (scene.id === activeId ? ' active' : '');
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
    el.oncontextmenu = (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      showContextMenu(ev.clientX, ev.clientY, [
        { label: 'Renombrar escena', action: () => renameScenePrompt(scene) },
        { label: 'Eliminar escena', danger: true, action: () => deleteScene(scene.id) },
      ]);
    };
    list.appendChild(el);
  }
  const active = currentScene();
  if (active && $('previewSceneBadge')) {
    $('previewSceneBadge').textContent = active.name;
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
    const kindLabel = KIND_LABELS[src.kind] || src.kind;
    el.innerHTML = `
      <div class="left">
        <button class="eye ${src.enabled ? '' : 'off'}" title="Mostrar/ocultar">${src.enabled ? '👁' : '🚫'}</button>
        <span>${escapeHtml(src.name)}</span>
      </div>
      <span class="meta">${escapeHtml(kindLabel)}</span>`;
    el.onclick = async (ev) => {
      if (ev.target?.classList?.contains('eye')) return;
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
    el.ondblclick = () => renameSourcePrompt(scene, src);
    el.oncontextmenu = (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      selectedSourceId = src.id;
      renderSources();
      showContextMenu(ev.clientX, ev.clientY, [
        { label: 'Renombrar fuente', action: () => renameSourcePrompt(scene, src) },
        { label: 'Pantalla completa', action: () => applyTransformPreset(scene, src, { x: 0, y: 0, width: 1, height: 1 }) },
        { label: 'Eliminar fuente', danger: true, action: () => deleteSource(scene.id, src.id) },
      ]);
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
        msgEl.textContent = cmd === 'select_window_capture'
          ? 'Captura de ventana activa.'
          : 'Captura de monitor activa por PipeWire.';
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
    $('targetMsg').textContent = isPortal ? 'Modo PipeWire activo.' : '';
  } else if (src.kind === 'window_capture') {
    $('windowSourceProps').style.display = 'block';
    const isPortal = (scenesState.portal_active_sources || []).includes(src.id);
    $('windowTargetMsg').textContent = isPortal
      ? 'Captura de ventana activa (PipeWire).'
      : 'Pulsa "Seleccionar ventana…" para capturar.';
  } else if (src.kind === 'camera') {
    $('cameraSourceProps').style.display = 'block';
    const sel = $('cameraDeviceSelect');
    sel.innerHTML = '';
    if (!cameraDevices.length) {
      const opt = document.createElement('option');
      opt.value = '';
      opt.textContent = 'No se detectaron cámaras (/dev/video*)';
      sel.appendChild(opt);
    } else {
      for (const cam of cameraDevices) {
        const opt = document.createElement('option');
        opt.value = cam.id;
        opt.textContent = cam.name;
        if ((s.device || cameraDevices[0].id) === cam.id) opt.selected = true;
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

function getCanvasDisplayRect() {
  const container = $('previewContainer');
  const canvas = $('previewCanvas');
  if (!container || !canvas) return null;
  const cw = container.clientWidth;
  const ch = container.clientHeight;
  const vw = canvas.width || 1280;
  const vh = canvas.height || 720;
  const scale = Math.min(cw / vw, ch / vh);
  const drawW = vw * scale;
  const drawH = vh * scale;
  const left = (cw - drawW) / 2;
  const top = (ch - drawH) / 2;
  return { left, top, width: drawW, height: drawH };
}

function renderGizmo() {
  const layer = $('gizmoLayer');
  if (!layer) return;
  layer.innerHTML = '';
  const src = currentSource();
  const scene = currentScene();
  if (!src || !scene || !src.enabled) return;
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
  let orig = { ...t };
  let live = { ...t };
  let throttleTimer = null;

  const commit = (finalSave) => {
    const push = () => {
      invokeCmd('update_source', {
        payload: { scene_id: scene.id, source_id: src.id, transform: live },
      })
        .then((res) => {
          scenesState = res;
        })
        .catch(() => {});
    };
    if (finalSave) {
      clearTimeout(throttleTimer);
      throttleTimer = null;
      push();
    } else if (!throttleTimer) {
      throttleTimer = setTimeout(() => {
        throttleTimer = null;
        push();
      }, 65);
    }
  };

  box.addEventListener('pointerdown', (ev) => {
    if (ev.button !== 0) return;
    ev.stopPropagation();
    ev.preventDefault();
    mode = ev.target === handle ? 'resize' : 'move';
    startX = ev.clientX;
    startY = ev.clientY;
    orig = { ...(src.transform || t) };
    live = { ...orig };
    box.setPointerCapture(ev.pointerId);
  });

  box.addEventListener('pointermove', (ev) => {
    if (!mode) return;
    const dx = (ev.clientX - startX) / rect.width;
    const dy = (ev.clientY - startY) / rect.height;
    if (mode === 'move') {
      live.x = Math.max(-0.5, Math.min(1.2, orig.x + dx));
      live.y = Math.max(-0.5, Math.min(1.2, orig.y + dy));
      box.style.left = rect.left + live.x * rect.width + 'px';
      box.style.top = rect.top + live.y * rect.height + 'px';
    } else {
      live.width = Math.max(0.08, Math.min(2.0, orig.width + dx));
      live.height = Math.max(0.08, Math.min(2.0, orig.height + dy));
      box.style.width = live.width * rect.width + 'px';
      box.style.height = live.height * rect.height + 'px';
    }
    src.transform = { ...live };
    commit(false);
  });

  const endDrag = () => {
    if (!mode) return;
    mode = null;
    commit(true);
  };
  box.addEventListener('pointerup', endDrag);
  box.addEventListener('pointercancel', endDrag);

  layer.appendChild(box);
}

// ============================================================
// Preview Renderer (Zero-leak, ETag-cached, Backpressure-safe)
// ============================================================

function syncPreviewStatus() {
  const scene = currentScene();
  const hasEnabled = !!scene && scene.sources.some((s) => s.enabled);
  const overlay = $('previewOverlay');
  const status = $('previewStatus');

  if (!hasEnabled) {
    previewWanted = false;
    overlay.classList.remove('hidden');
    overlay.textContent = 'Sin fuentes activas en la escena';
    status.textContent = 'Sin fuentes';
    status.style.color = '#9aa6bd';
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
    status.textContent = 'Ventana pendiente de selección';
    status.style.color = '#ffcc66';
  }
}

async function drawBlobToCanvas(blob) {
  const canvas = $('previewCanvas');
  if (!canvas) return;
  const ctx = canvas.getContext('2d');
  if (typeof createImageBitmap === 'function') {
    const bitmap = await createImageBitmap(blob);
    try {
      if (canvas.width !== bitmap.width || canvas.height !== bitmap.height) {
        canvas.width = bitmap.width;
        canvas.height = bitmap.height;
        renderGizmo();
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
        renderGizmo();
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
  const status = $('previewStatus');
  let lastEtag = null;
  let okOnce = false;

  async function loop() {
    while (true) {
      const fps = Math.min(60, Math.max(1, lastConfig?.encoding?.capture_fps || 60));
      const frameMs = Math.round(1000 / fps);
      const started = performance.now();

      if (previewWanted && !document.hidden) {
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
              status.textContent = `Vista previa activa (${Math.round(blob.size / 1024)} KB)`;
              status.style.color = '#8ee6c8';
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
            status.textContent = 'Vista previa activa (IPC)';
            status.style.color = '#8ee6c8';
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

    if (kind === 'window_capture') {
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
  msgEl.textContent = 'Abriendo selector de COSMIC/PipeWire…';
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
  if (m) m.style.display = 'none';
}

function showContextMenu(x, y, items) {
  const m = $('contextMenu');
  if (!m) return;
  m.innerHTML = '';
  for (const it of items) {
    const el = document.createElement('div');
    el.className = 'ctx-item' + (it.danger ? ' ctx-danger' : '');
    el.textContent = it.label;
    el.onclick = (ev) => {
      ev.stopPropagation();
      hideContextMenu();
      it.action();
    };
    m.appendChild(el);
  }
  m.style.display = 'block';
  const maxX = window.innerWidth - 205;
  const maxY = window.innerHeight - items.length * 34 - 16;
  m.style.left = Math.max(8, Math.min(x, maxX)) + 'px';
  m.style.top = Math.max(8, Math.min(y, maxY)) + 'px';
}

function openSettings() {
  $('settingsModal').style.display = 'block';
  $('modalBackdrop').style.display = 'block';
  hideContextMenu();
}
function closeSettings() {
  $('settingsModal').style.display = 'none';
  $('modalBackdrop').style.display = 'none';
}
function openAbout() {
  $('aboutModal').style.display = 'block';
  $('modalBackdrop').style.display = 'block';
  hideContextMenu();
}
function closeAbout() {
  $('aboutModal').style.display = 'none';
  $('modalBackdrop').style.display = 'none';
}
function closeMenus() {
  document.querySelectorAll('.menu-dropdown').forEach((d) => (d.hidden = true));
  document.querySelectorAll('.menu-trigger').forEach((t) => t.setAttribute('aria-expanded', 'false'));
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

$('btnOpenFolder').onclick = () => invokeCmd('open_recordings_folder').catch((e) => alert(e));
$('btnCloseSettings').onclick = closeSettings;
$('btnCloseAbout').onclick = closeAbout;
$('modalBackdrop').onclick = () => {
  closeSettings();
  closeAbout();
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
  if (e.key !== 'Escape') return;
  hideContextMenu();
  closeMenus();
  closeSettings();
  closeAbout();
  $('outputPanel')?.classList.remove('open');
});

$('menubar').addEventListener('click', async (event) => {
  const trigger = event.target.closest('.menu-trigger');
  if (trigger) {
    const dropdown = trigger.parentElement.querySelector('.menu-dropdown');
    const shouldOpen = dropdown.hidden;
    closeMenus();
    dropdown.hidden = !shouldOpen;
    trigger.setAttribute('aria-expanded', String(shouldOpen));
    return;
  }
  const item = event.target.closest('.menu-item');
  if (!item) return;
  closeMenus();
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
  showContextMenu(bounds.left, bounds.bottom + 4, [
    { label: '🖥 Captura de pantalla / monitor', action: () => addSourceOfKind('screen_capture') },
    { label: '🪟 Captura de ventana (PipeWire)', action: () => addSourceOfKind('window_capture') },
    { label: '📷 Cámara web / Capturadora', action: () => addSourceOfKind('camera') },
    { label: '🖼 Imagen / Logo', action: () => addSourceOfKind('image') },
    { label: '🎬 Vídeo / Media en bucle', action: () => addSourceOfKind('media') },
    { label: '🔤 Texto / Banner', action: () => addSourceOfKind('text') },
    { label: '🎨 Fondo sólido / Barras', action: () => addSourceOfKind('color') },
  ]);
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
  $('targetMsg').textContent = 'Aplicando monitor; confirma la pantalla en COSMIC si aparece el selector…';
  try {
    const target = await invokeCmd('set_capture_target', {
      payload: { target_id: targetId, scene_id: scene.id, source_id: src.id },
    });
    await loadScenes();
    $('targetMsg').textContent = scenesState.portal_active_sources?.includes(src.id)
      ? 'Captura fluida PipeWire activa.'
      : 'Monitor: ' + target.id;
  } catch (e) {
    $('targetMsg').textContent = 'Error: ' + (e.message || e);
  }
};

$('btnSelectWindow').onclick = async () => {
  const scene = currentScene();
  const src = currentSource();
  if (scene && src && src.kind === 'window_capture') {
    await triggerPortalCapture('select_window_capture', scene, src);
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

function enableSplitter(handle, axis, sign, getValue, setValue, storageKey) {
  if (!handle) return;
  const coord = (ev) => (axis === 'x' ? ev.clientX : ev.clientY);
  let startCoord = 0;
  let startVal = 0;
  let dragging = false;

  const finish = () => {
    if (!dragging) return;
    dragging = false;
    handle.classList.remove('dragging');
    document.body.style.userSelect = '';
    document.body.style.cursor = '';
    localStorage.setItem(storageKey, String(Math.round(getValue())));
  };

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
    if (dragging) setValue(startVal + (coord(ev) - startCoord) * sign);
  });
  handle.addEventListener('pointerup', finish);
  handle.addEventListener('pointercancel', finish);
}

setDockHeight(dockHeight);
updateDockColumns();
enableSplitter($('dockHeightSplitter'), 'y', -1, () => dockHeight, setDockHeight, 'pingulive-dock-height');
enableSplitter(
  $('dockWidthSplitter'),
  'x',
  1,
  () => colWidths[0] ?? dockPanels[0].getBoundingClientRect().width,
  (w) => {
    colWidths[0] = Math.max(140, Math.min(dock.clientWidth - 520, w));
    updateDockColumns();
  },
  'pingulive-col-0'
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
  'pingulive-col-1'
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
  'pingulive-col-2'
);

window.addEventListener('resize', () => {
  setDockHeight(dockHeight);
  renderGizmo();
});

// Boot sequence
(async function init() {
  await loadConfig();
  await Promise.all([loadDevices(), loadScenes(), refreshGpuBadge(), refreshStatus()]);
  startPreviewLoop();
  startAudioMeterLoop();
  setInterval(refreshStatus, 1000);
})();
