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

const ICON_EYE = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M2 12s3.5-6 10-6 10 6 10 6-3.5 6-10 6-10-6-10-6Z"/><circle cx="12" cy="12" r="2.7"/></svg>';
const ICON_EYE_OFF = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 3l18 18"/><path d="M10.7 6.3A11.5 11.5 0 0 1 12 6c6.5 0 10 6 10 6a15.6 15.6 0 0 1-3.8 4.4M9.5 9.6A2.7 2.7 0 0 0 12 14.7c.8 0 1.5-.3 2-.9M6.2 6.3C2.8 8.2 2 12 2 12s3.5 6 10 6c1.3 0 2.5-.2 3.6-.6"/></svg>';
const ICON_LOCK = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="5" y="10" width="14" height="10" rx="2.2"/><path d="M8 10V7a4 4 0 1 1 8 0v3"/></svg>';
const ICON_UNLOCK = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="5" y="10" width="14" height="10" rx="2.2"/><path d="M8 10V7a4 4 0 0 1 7.7-1.5"/></svg>';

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
      </div>
      <div class="source-actions">
        <span class="meta">${escapeHtml(kindLabel)}</span>
        <button class="eye ${src.enabled ? '' : 'off'}" type="button" title="${src.enabled ? 'Ocultar' : 'Mostrar'} ${escapeHtml(src.name)}" aria-label="Visibilidad de ${escapeHtml(src.name)}" aria-pressed="${src.enabled}">${src.enabled ? ICON_EYE : ICON_EYE_OFF}</button>
        <button class="lock ${src.settings?.locked ? 'on' : ''}" type="button" title="${src.settings?.locked ? 'Desbloquear posición' : 'Fijar posición'} ${escapeHtml(src.name)}" aria-label="Bloqueo de posición de ${escapeHtml(src.name)}" aria-pressed="${!!src.settings?.locked}">${src.settings?.locked ? ICON_LOCK : ICON_UNLOCK}</button>
      </div>`;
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
      const freshScene = currentScene() || scene;
      const freshSrc = freshScene.sources?.find((s) => s.id === src.id) || src;
      openSourceProperties(freshScene, freshSrc);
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
      const selectedWindow = windowPicker.windows.find((w) => w.id === s.device);
      $('windowListMsg').textContent = isPortal
        ? 'Captura de ventana activa.'
        : s.device
          ? 'Ventana: ' + (selectedWindow?.title || s.device)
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

