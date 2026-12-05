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
    syncResolutionSelect(c.encoding.resolution || '1920x1080');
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
        resolution: currentResolutionValue() || '1920x1080',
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

