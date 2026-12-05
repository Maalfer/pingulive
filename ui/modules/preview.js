// ============================================================
// Interactive Canvas Transform Gizmo
// ============================================================

function updatePreviewOutputLabel() {
  const resolution = lastConfig?.encoding?.resolution || currentResolutionValue() || '1920x1080';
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

