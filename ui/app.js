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
