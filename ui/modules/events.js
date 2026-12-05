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

