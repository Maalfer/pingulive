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
