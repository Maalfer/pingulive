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

