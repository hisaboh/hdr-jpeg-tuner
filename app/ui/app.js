// HDR JPEG Tuner UI. Shows images made by the Rust side (h2s:// protocol) and sends the user's choices back.
'use strict';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const BASE = navigator.userAgent.includes('Windows') ? 'http://h2s.localhost/' : 'h2s://localhost/';

const TICKS = [0, 25, 50, 75, 100, 125];  // labels under the sliders (click to jump)
const METHODS = {
  camera: { name: 'Original', sub: 'カメラのSDR' },
  mertens: { name: 'Mertens', sub: '自然' },
  bt2390: { name: 'BT.2390', sub: '控えめ' },
  guided: { name: 'Guided', sub: '強め' },
  hable: { name: 'Hable', sub: 'フィルム調' },
  reinhard: { name: 'Reinhard', sub: 'やわらか' },
  aces: { name: 'ACES', sub: '映画調・濃い' },
  agx: { name: 'AgX', sub: '白へ自然に' },
  drago: { name: 'Drago', sub: '平坦・明るい' },
  llf: { name: 'Laplacian', sub: '局所コントラスト' },
  gainmask: { name: 'Gain Mask', sub: '明部だけ強調' },
  fp_shadow: { name: 'fp Style', sub: 'fp風に締める' },
  clear: { name: 'Clear', sub: '抜けを良く' },
};
const DEFAULT = { hdr: 100, method: null, sdr: 0 };

let S = null;        // session view from Rust
let tiles = [];      // tile element of each image (moved between groups, never rebuilt)
let order = [];      // image indices in display order
let picked = new Set(); // selected images (several with ⌘/Ctrl/Shift); `sel` is the one shown in the detail
let anchor = -1;     // start of a Shift range
let sel = -1;        // selected index
let ranking = null;  // [{method, q}] for the selected image
let prepToken = 0;
let exporting = false;
let cancelling = false;
let updating = null;    // the running update of the app: { done, total, installing }
let checking = null;    // the update check asked for from the menu, while its dialog is shown
let menuSent = '';      // last menu state sent to Rust (updateMenu runs from early on)
let holdingDefault = false;  // the defaults are shown (button / D key held, or the menu switch)

const $ = (id) => document.getElementById(id);
const isMac = navigator.userAgent.includes('Mac');
if (isMac) document.body.classList.add('mac');  // window buttons over the content
const plain = (m) => (m ? m.split('@')[0] : null);
const same = (a, b) => !!a && !!b && a.hdr === b.hdr && plain(a.method) === plain(b.method) && a.sdr === b.sdr;
// the same result and the same automatic / by-hand state (`manual`: effect -> % set by hand)
const sameSettings = (a, b) => same(a, b) && Object.keys({ ...a.manual, ...b.manual }).every((m) => a.manual[m] === b.manual[m]);
// ... and both in the trash group or both not (`trashed`)
const sameState = (a, b) => sameSettings(a, b) && !!a.trashed === !!b.trashed;
const isDefault = (c) => c.hdr === 100 && (!c.method || c.sdr === 0);
const reencodes = (c) => !!c.method && c.sdr > 0;
const gmId = () => (S.exact_hdr ? 'full' : 'original');
const pct = (v) => `${v}%`;

// ------------------------------------------------------------------ folder

async function openDropped(path) {
  if (updating) return;
  if (exporting) return message('開けません', '<p>書き出し中は別のフォルダを開けません。</p>');
  try {
    await open(path);
  } catch (e) {
    message('開けませんでした', esc(String(e)));
  }
}

async function pickAndOpen() {
  if (updating) return;
  if (exporting) return message('開けません', '<p>書き出し中は別のフォルダを開けません。</p>');
  const path = await invoke('pick_folder');
  if (!path) return;
  try {
    await open(path);
  } catch (e) {
    message('開けませんでした', esc(String(e)));
  }
}

async function open(path) {
  show(await invoke('open_folder', { path }));
}

async function show(view) {
  S = view;
  S.files.forEach((f) => { f.choice.method = plain(f.choice.method); f.choice.manual = f.manual || {}; f.choice.trashed = !!f.trashed; f.seq = 0; });
  trashOpen = false;
  autos.clear();
  $('welcome').hidden = true;
  $('app').hidden = false;
  saveUsage();
  clearHistory();
  buildGrid();
  select(order.length ? order[0] : -1);
  updateCounts();
  const known = await invoke('statuses', { session: S.id });
  known.forEach((st, i) => { if (st && !S.files[i].status) applyStatus(i, st); });
  const notes = [];
  if (S.warning) notes.push(`<p>${esc(S.warning)}</p>`);
  if (S.invalidated.length) {
    notes.push(`<p>次の画像は、前回から元のファイルが変わっていたため、選んだ設定を初期値に戻しました。</p>${list(S.invalidated)}`);
  }
  if (notes.length) message('お知らせ', notes.join(''));
}

// ------------------------------------------------------------------ grid

function buildGrid() {
  tiles = S.files.map((f, i) => {
    const t = document.createElement('div');
    t.className = 'tile';
    t.innerHTML = `<div class="thumb"><span class="loading">読み込み中</span></div><div class="name"></div><div class="badges"></div>`;
    // a file in a subfolder: its name on the tile, the folder in the tooltip
    t.querySelector('.name').textContent = f.name.split('/').pop();
    t.title = f.name;
    t.addEventListener('pointerdown', (e) => tilePointerDown(e, i));
    t.addEventListener('contextmenu', (e) => tileContextMenu(e, i));
    return t;
  });
  regroup();
  S.files.forEach((_, i) => updateTile(i));
}

// ------------------------------------------------------------------ groups (same HDR strength / SDR method / strength)

const METHOD_ORDER = Object.keys(METHODS);

// ---- order of the effect row (remembered): two scores Rust computes per image and strength,
// or two orders known here (ADR 0017)
const SORTS = {
  similar: 'HDRに似ている順',
  structure: 'HDRに構造が似ている順',
  name: '名前順',
  usage: 'よく使われる順',
};
const ranked = (k) => k === 'similar' || k === 'structure';
let sortMode = SORTS[localStorage.getItem('h2s.methodSort')] ? localStorage.getItem('h2s.methodSort') : 'similar';

// Use counts: per folder, how many images use each effect (changed images only: the camera SDR
// counts when the HDR strength was changed). Kept for every folder opened, summed for the order.
const USAGE_KEY = 'h2s.usage';
function folderUsage() {
  const n = {};
  for (const f of S.files) {
    const c = f.choice;
    if (isDefault(c) || c.trashed) continue;
    const m = reencodes(c) ? plain(c.method) : 'camera';
    n[m] = (n[m] || 0) + 1;
  }
  return n;
}
function saveUsage() {
  if (!S) return;
  const all = JSON.parse(localStorage.getItem(USAGE_KEY) || '{}');
  all[S.input] = folderUsage();
  localStorage.setItem(USAGE_KEY, JSON.stringify(all));
}
function usageCounts() {
  const all = JSON.parse(localStorage.getItem(USAGE_KEY) || '{}');
  if (S) all[S.input] = folderUsage();
  const n = {};
  for (const counts of Object.values(all)) for (const [m, k] of Object.entries(counts)) n[m] = (n[m] || 0) + k;
  return n;
}

/** The order for name / usage: fixed while an image is shown (clicking does not move the cards). */
function localOrder() {
  if (sortMode === 'name') {
    // the camera SDR first (the starting point), then by name
    return ['camera', ...METHOD_ORDER.filter((m) => m !== 'camera').sort((a, b) => METHODS[a].name.localeCompare(METHODS[b].name, 'en', { sensitivity: 'base' }))];
  }
  const n = usageCounts();
  return [...METHOD_ORDER].sort((a, b) => (n[b] || 0) - (n[a] || 0) || METHOD_ORDER.indexOf(a) - METHOD_ORDER.indexOf(b));
}
// one conversion: a camera SDR has no strength
const norm = (c) => (c.method && c.sdr > 0 ? { hdr: c.hdr, method: plain(c.method), sdr: c.sdr } : { hdr: c.hdr, method: null, sdr: 0 });
const TRASH = 'trash';  // the group of the photos moved to the trash, always last
const groupKey = (c) => { if (c.trashed) return TRASH; const n = norm(c); return `${n.hdr}|${n.method || 'camera'}|${n.sdr}`; };
function groupLabel(c) {
  if (c.trashed) return 'ゴミ箱';
  const n = norm(c);
  const sdr = n.method ? `${METHODS[n.method].name} ${pct(n.sdr)}` : METHODS.camera.name;
  return `HDR ${pct(n.hdr)} ・ ${sdr}` + (isDefault(n) ? '（初期値）' : '');
}

/** Put every tile into the section of its conversion. Sections: initial value first, then by method / strength. */
// groups folded by the user (by group key, kept across launches); a folded group still takes drops
const collapsed = new Set(JSON.parse(localStorage.getItem('h2s.collapsed') || '[]'));
// the trash group is folded each time a folder is opened
let trashOpen = false;
const isFolded = (k) => (k === TRASH ? !trashOpen : collapsed.has(k));
const isShown = (i) => !tiles[i].closest('.group')?.classList.contains('collapsed');
function toggleGroup(sec) {
  const k = sec.dataset.key;
  if (k === TRASH) trashOpen = !trashOpen;
  else if (collapsed.has(k)) collapsed.delete(k); else collapsed.add(k);
  sec.classList.toggle('collapsed', isFolded(k));
  sec.querySelector('.group-head').setAttribute('aria-expanded', String(!isFolded(k)));
  localStorage.setItem('h2s.collapsed', JSON.stringify([...collapsed]));
}

function regroup() {
  const g = $('grid');
  const scroll = g.scrollTop;
  const groups = new Map();
  S.files.forEach((f, i) => {
    const k = groupKey(f.choice);
    if (!groups.has(k)) groups.set(k, { choice: { ...norm(f.choice), trashed: f.choice.trashed }, items: [] });
    groups.get(k).items.push(i);
  });
  const rank = (c) => [c.trashed ? 1 : 0, isDefault(c) ? 0 : 1, METHOD_ORDER.indexOf(c.method || 'camera'), -c.sdr, -c.hdr];
  const sorted = [...groups.values()].sort((a, b) => {
    const x = rank(a.choice), y = rank(b.choice);
    for (let j = 0; j < x.length; j++) if (x[j] !== y[j]) return x[j] - y[j];
    return 0;
  });
  g.replaceChildren();
  order = [];
  for (const grp of sorted) {
    const sec = document.createElement('section');
    sec.className = 'group';
    sec.dataset.key = groupKey(grp.choice);
    sec.groupChoice = grp.choice;
    sec.classList.toggle('collapsed', isFolded(sec.dataset.key));
    sec.classList.toggle('trash', !!grp.choice.trashed);
    sec.innerHTML = `<div class="group-head" role="button" aria-expanded="${!isFolded(sec.dataset.key)}" title="クリックで折りたたむ／広げる"><span class="chev" aria-hidden="true"></span><span class="group-name"></span><span class="group-count"></span></div><div class="group-tiles"></div>`;
    sec.querySelector('.group-head').addEventListener('click', () => toggleGroup(sec));
    sec.querySelector('.group-name').textContent = groupLabel(grp.choice);
    sec.querySelector('.group-count').textContent = `${grp.items.length}枚`;
    const box = sec.querySelector('.group-tiles');
    grp.items.forEach((i) => { box.appendChild(tiles[i]); order.push(i); });
    g.appendChild(sec);
  }
  g.scrollTop = scroll;
  if (sel >= 0 && tiles[sel]) tiles[sel].scrollIntoView({ block: 'nearest' });
}

// Drag a tile onto another group: the image gets that group's conversion. A press without
// moving is a click (select). Pointer events, not HTML5 drag and drop: the window takes file drops.
let drag = null;
function tilePointerDown(e, i) {
  if (e.button !== 0 || (isMac && e.ctrlKey)) return;  // macOS: Control-click is a right click
  // dragging a selected tile moves the whole selection; another tile moves alone
  const items = picked.has(i) && picked.size > 1 ? order.filter((k) => picked.has(k)) : [i];
  drag = { i, items, x: e.clientX, y: e.clientY, ghost: null, target: null };
  tiles[i].setPointerCapture(e.pointerId);
  tiles[i].onpointermove = (m) => {
    if (!drag) return;
    if (!drag.ghost) {
      if (Math.hypot(m.clientX - drag.x, m.clientY - drag.y) < 6 || exporting) return;
      drag.ghost = tiles[i].cloneNode(true);
      drag.ghost.classList.add('ghost');
      drag.ghost.style.width = `${tiles[i].offsetWidth}px`;
      if (drag.items.length > 1) drag.ghost.insertAdjacentHTML('beforeend', `<span class="ghost-count">${drag.items.length}枚</span>`);
      document.body.appendChild(drag.ghost);
      document.body.classList.add('dragging');
      drag.items.forEach((k) => tiles[k].classList.add('lifted'));
    }
    drag.ghost.style.transform = `translate(${m.clientX + 8}px, ${m.clientY + 8}px)`;
    const sec = document.elementFromPoint(m.clientX, m.clientY)?.closest('.group');
    const target = sec && drag.items.some((k) => groupKey(S.files[k].choice) !== sec.dataset.key) ? sec : null;
    if (target !== drag.target) {
      drag.target?.classList.remove('drop');
      target?.classList.add('drop');
      drag.target = target;
    }
  };
  tiles[i].onpointerup = tiles[i].onpointercancel = (u) => {
    tiles[i].onpointermove = tiles[i].onpointerup = tiles[i].onpointercancel = null;
    const d = drag;
    drag = null;
    if (!d) return;
    if (!d.ghost) { if (u.type === 'pointerup') clickTile(i, u); return; }
    d.ghost.remove();
    document.body.classList.remove('dragging');
    d.items.forEach((k) => tiles[k].classList.remove('lifted'));
    d.target?.classList.remove('drop');
    if (d.target && u.type === 'pointerup') {
      const c = d.target.groupChoice;
      if (d.items.length === 1) select(i);
      else if (!picked.has(sel)) select(i, 'keep');
      if (c.trashed) setChoices(d.items, (own) => ({ ...own, trashed: true }));
      // exactly the group's strength: by hand from now on
      else setChoices(d.items, (own) => byHand({ ...own, hdr: c.hdr, method: c.method, trashed: false }, c.sdr));
    }
  };
}

// Press on an empty part of the list and drag: select the tiles the rectangle touches
// (with ⌘/Ctrl/Shift: added to the selection). The list scrolls when the pointer nears its edge.
let marquee = null;
$('grid').addEventListener('pointerdown', (e) => {
  if (e.button !== 0 || !S || e.target.closest('.tile') || e.target.closest('.group-head')) return;
  const g = $('grid');
  const r = g.getBoundingClientRect();
  marquee = {
    x0: e.clientX - r.left + g.scrollLeft, y0: e.clientY - r.top + g.scrollTop,
    cx: e.clientX, cy: e.clientY,
    base: e.metaKey || e.ctrlKey || e.shiftKey ? new Set(picked) : new Set(),
    box: null, raf: 0,
  };
  g.setPointerCapture(e.pointerId);
  e.preventDefault();
});
$('grid').addEventListener('pointermove', (e) => {
  if (!marquee) return;
  marquee.cx = e.clientX;
  marquee.cy = e.clientY;
  if (!marquee.box) {
    const g = $('grid');
    const r = g.getBoundingClientRect();
    if (Math.hypot(e.clientX - r.left + g.scrollLeft - marquee.x0, e.clientY - r.top + g.scrollTop - marquee.y0) < 4) return;
    marquee.box = document.createElement('div');
    marquee.box.className = 'marquee';
    g.appendChild(marquee.box);
    const tick = () => {
      if (!marquee) return;
      const rr = g.getBoundingClientRect();
      const edge = 30;
      if (marquee.cy < rr.top + edge) g.scrollTop -= Math.ceil((rr.top + edge - marquee.cy) / 3);
      else if (marquee.cy > rr.bottom - edge) g.scrollTop += Math.ceil((marquee.cy - rr.bottom + edge) / 3);
      updateMarquee();
      marquee.raf = requestAnimationFrame(tick);
    };
    marquee.raf = requestAnimationFrame(tick);
  }
  updateMarquee();
});
function updateMarquee() {
  const g = $('grid');
  const r = g.getBoundingClientRect();
  const x1 = Math.min(Math.max(marquee.cx - r.left, 0), g.clientWidth) + g.scrollLeft;
  const y1 = Math.min(Math.max(marquee.cy - r.top, 0), g.clientHeight) + g.scrollTop;
  const L = Math.min(marquee.x0, x1), T = Math.min(marquee.y0, y1), W = Math.abs(x1 - marquee.x0), H = Math.abs(y1 - marquee.y0);
  Object.assign(marquee.box.style, { left: `${L}px`, top: `${T}px`, width: `${W}px`, height: `${H}px` });
  const next = new Set(marquee.base);
  for (const i of order) {
    if (!isShown(i)) continue;
    const t = tiles[i].getBoundingClientRect();
    const tl = t.left - r.left + g.scrollLeft, tt = t.top - r.top + g.scrollTop;
    if (tl < L + W && tl + t.width > L && tt < T + H && tt + t.height > T) next.add(i);
  }
  picked = next;
  tiles.forEach((t, k) => t.classList.toggle('picked', picked.has(k)));
  document.body.classList.toggle('multi', picked.size > 1);
  updateCounts();
}
function endMarquee() {
  if (!marquee) return;
  const m = marquee;
  marquee = null;
  cancelAnimationFrame(m.raf);
  if (!m.box) return;  // a plain click on an empty part: nothing changes
  m.box.remove();
  if (!picked.size) { select(sel); return; }
  // the detail shows a selected image: keep the current one when it is selected
  select(picked.has(sel) ? sel : order.find((k) => picked.has(k)), 'keep');
}
$('grid').addEventListener('pointerup', endMarquee);
$('grid').addEventListener('pointercancel', endMarquee);

function updateTile(i) {
  const f = S.files[i];
  const t = tiles[i];
  if (!t) return;
  t.classList.toggle('sel', i === sel);
  const th = t.querySelector('.thumb');
  if (f.status && f.status.ok && !th.querySelector('img')) {
    th.innerHTML = `<img loading="lazy" src="${BASE}thumb/${S.id}/${i}" alt="">`;
  }
  t.classList.toggle('bad', !!(f.status && !f.status.ok));
  if (f.status && !f.status.ok && !t.querySelector('.bad-label')) {
    th.innerHTML = '';
    t.insertAdjacentHTML('beforeend', '<div class="bad-label">対象外</div>');
  }
  const b = t.querySelector('.badges');
  // changed from the defaults: a dot (no label for exported ones)
  b.innerHTML = isDefault(f.choice) ? '' : '<span class="dot changed" title="変更あり"></span>';
}

function updateCounts() {
  const trashed = S.files.filter((f) => f.choice.trashed).length;
  const n = S.files.length - trashed;
  const bad = S.files.filter((f) => f.status && !f.status.ok).length;
  $('grid-count').textContent = `${n}枚` + (bad ? `（対象外 ${bad}枚）` : '') + (S.excluded.length ? `（除外 ${S.excluded.length}枚）` : '') + (trashed ? `（ゴミ箱 ${trashed}枚）` : '')
    + (picked.size > 1 ? ` ・ ${picked.size}枚選択中` : '');
  // with the thumbnails hidden: changes still go to the whole selection
  $('p-name').textContent = S.files[sel]?.name ?? '';
  $('p-count').hidden = picked.size < 2;
  $('p-count').textContent = `${picked.size}枚選択中`;
  $('grid-count').title = S.excluded.map(([name, e]) => `除外：${name}（${e}）`).join('\n');
  $('b-export').disabled = exporting || autoBusy > 0;
  // reset works on the whole selection: usable when any selected image was changed
  const f = S.files[sel];
  $('d-reset').disabled = !f || !f.status?.ok
    || [...(picked.has(sel) ? picked : [sel])].every((i) => isDefault(S.files[i].choice));
  updateMenu();
}

/** o: export conditions (the saved ones by default, or the export dialog's). */
function needsExport(f, o = S) {
  if (f.choice.trashed) return false;
  if (o.only_changed && isDefault(f.choice) && !f.exported) return false;
  const staleGm = !!f.exported && same(f.exported, f.choice) && reencodes(f.choice) && f.exported_gainmap !== (o.exact_hdr ? 'full' : 'original');
  return !same(f.exported, f.choice) || staleGm || (o.export_sdr && !f.exported_sdr);
}

// ------------------------------------------------------------------ detail

// The shown image's preview comes first: the ranking and the effect thumbnails (which keep every
// core busy) start once it is on screen, or after a short while at the latest.
let ready = { key: '', done: true, waiting: [] };
function waitReady(key) {
  ready = { key, done: false, waiting: [] };
  setTimeout(() => markReady(key), 1500);
}
function markReady(key) {
  if (ready.key !== key || ready.done) return;
  ready.done = true;
  ready.waiting.splice(0).forEach((f) => f());
}
function afterReady(f) {
  if (ready.done) f(); else ready.waiting.push(f);
}

/** Show image i in the detail. mode: 'only' (single selection), 'add' (keep the others), 'keep'. */
function select(i, mode = 'only') {
  hoverSeq++;
  clearTimeout(hoverTimer);
  if (i !== sel) endDefault();
  hovering = null;
  const prev = sel;
  sel = i;
  if (mode === 'only') { picked = new Set(i >= 0 ? [i] : []); anchor = i; }
  else if (mode === 'add' && i >= 0) picked.add(i);
  tiles.forEach((t, k) => t.classList.toggle('picked', picked.has(k)));
  document.body.classList.toggle('multi', picked.size > 1);
  if (prev >= 0) updateTile(prev);
  updateCounts();
  if (i < 0) return;
  updateTile(i);
  tiles[i].scrollIntoView({ block: 'nearest' });
  if (prev === i) return;
  ranking = null;
  waitReady(`${S.id}/${i}`);
  renderDetail();
  afterReady(prepare);
}

/** Click on a tile: plain = only it, ⌘/Ctrl = add or remove, Shift = range in display order. */
function clickTile(i, e) {
  if (e.shiftKey && anchor >= 0) {
    const a = order.indexOf(anchor), b = order.indexOf(i);
    picked = new Set(order.slice(Math.min(a, b), Math.max(a, b) + 1));
    select(i, 'keep');
  } else if (e.metaKey || e.ctrlKey) {
    anchor = i;
    if (picked.has(i) && picked.size > 1) {
      picked.delete(i);
      select(i === sel ? [...picked].pop() : sel, 'keep');
    } else {
      select(i, 'add');
    }
  } else {
    select(i);
  }
}

async function prepare() {
  if (!detailShown()) return;  // done when the panel is shown again
  const i = sel;
  const f = S.files[i];
  if (!f.status || !f.status.ok) return;
  const token = ++prepToken;
  if (!ranked(sortMode)) return;
  try {
    const r = await invoke('prepare', { index: i, hdr: f.choice.hdr, sort: sortMode });
    if (token !== prepToken) return;
    ranking = r.ranking;
    renderMethods();
  } catch (e) {
    if (token === prepToken) message('プレビューを作れませんでした', esc(String(e)));
  }
}

function renderDetail() {
  if (!detailShown()) return;  // nothing to render for a hidden panel; done when it is shown again
  const f = S.files[sel];
  const st = f.status;
  $('d-meta').textContent = st && st.ok ? `HDRの伸びしろ ${st.headroom.toFixed(1)}段` : '';
  // only worth saying when the HDR cannot be seen on this screen
  $('hdr-env').textContent = matchMedia('(dynamic-range: high)').matches ? '' : 'この画面はSDR表示（HDRは確認できません）';
  const ok = !!(st && st.ok);
  $('unsupported').hidden = !st || st.ok;
  $('unsupported').textContent = st && !st.ok ? `この画像は変換できません（そのままコピーします）：${st.error}` : '';
  $('controls').style.visibility = ok || !st ? 'visible' : 'hidden';
  const useGpu = GPUView.ok && ok;
  $('compare').classList.toggle('gpu', useGpu);
  gpu.on = useGpu;
  if (useGpu) {
    $('hdr-img').removeAttribute('src');
    $('sdr-img').removeAttribute('src');
    Object.assign($('sdr-img').dataset, { low: '', full: '', hi: '' });
    gpu.k = f.choice.hdr;
    if (gpu.key !== `${S.id}/${sel}`) gpuOpen(sel);
    setSdrImage();
  } else {
    $('hdr-img').src = `${BASE}hdr/${S.id}/${sel}/${ok ? f.choice.hdr : 100}`;
  }
  if (useGpu) { /* drawn by the GPU */ } else if (ok) setSdrImage();
  else {
    // not convertible: it is copied as it is, so show the file itself
    $('sdr-busy').hidden = true;
    Object.assign($('sdr-img').dataset, { low: '', full: '', hi: '' });
    $('sdr-img').src = `${BASE}hdr/${S.id}/${sel}/100`;
    markReady(`${S.id}/${sel}`);
  }
  setSlider('sl-hdr', f.choice.hdr, !ok);
  setSlider('sl-sdr', f.choice.method ? f.choice.sdr : 0, !ok || !f.choice.method);
  renderMethods();
}

function setSdrImage(c = S.files[sel].choice) {
  if (gpu.on) { gpuSdr(c); return; }
  const m = c.method || 'camera';
  const img = $('sdr-img');
  const t = c.method ? c.sdr : 0;
  const src = `${BASE}sdr/${S.id}/${sel}/${m}/${t}`;
  if (img.dataset.low === src) return;
  img.dataset.low = src;
  img.dataset.full = `${BASE}sdrfull/${S.id}/${sel}/${m}/${t}`;
  img.dataset.hi = '';
  $('sdr-busy').textContent = '作成中…';
  $('sdr-busy').hidden = false;
  const key = `${S.id}/${sel}`;
  img.onload = img.onerror = () => {
    markReady(key);
    if (img.getAttribute('src') === src) $('sdr-busy').hidden = true;
    requestHiRes();
  };
  img.src = src;
}

// ------------------------------------------------------------------ effect preview on hover

let hovering = null;   // choice previewed while the pointer is over an effect thumbnail
let hoverTimer = 0;
let hoverSeq = 0;
function startHover(i, m) {
  clearTimeout(hoverTimer);
  const seq = ++hoverSeq;
  // a short delay: sweeping across the row does not request every effect
  hoverTimer = setTimeout(async () => {
    if (sel !== i) return;
    const c = withMethod(S.files[i].choice, m);
    if (c.sdr === null) {
      try { [c.sdr] = await autoStrengths(i, [m]); } catch { return; }
      if (seq !== hoverSeq || sel !== i) return;
    }
    hovering = c;
    setSdrImage(hovering);
  }, 60);
}
function endHover() {
  hoverSeq++;
  clearTimeout(hoverTimer);
  if (!hovering) return;
  hovering = null;
  if (sel >= 0 && S.files[sel].status?.ok) setSdrImage();
}

// ------------------------------------------------------------------ sliders (0..125 %)
// While dragging, the image under the slider follows (debounced); the choice is saved on release.

const SLIDERS = {
  'sl-hdr': {
    preview: (v) => {
      if (gpu.on) { gpu.k = v; gpuDraw(); } else $('hdr-img').src = `${BASE}hdr/${S.id}/${sel}/${v}`;
    },
    commit: (v) => change({ hdr: v }),
    snap: [100],  // the original strength is easy to hit
  },
  'sl-sdr': {
    preview: (v) => setSdrImage({ ...S.files[sel].choice, sdr: v }),
    commit: (v) => change((c) => byHand(c, v)),
    snap: [100],
  },
};

function sliderValue(id, raw) {
  const v = Math.round(Number(raw));
  const near = SLIDERS[id].snap.find((p) => Math.abs(p - v) <= 2);
  return near ?? v;
}

function setSlider(id, value, disabled) {
  const el = $(id);
  const input = el.querySelector('input');
  if (el.dataset.dragging !== '1') input.value = value;
  input.disabled = disabled;
  el.classList.toggle('disabled', disabled);
  el.querySelector('output').textContent = disabled && id === 'sl-sdr' ? '—' : pct(value);
  el.style.setProperty('--fill', `${(value / 125) * 100}%`);
  if (id === 'sl-sdr') renderAuto();
}

// ---- automatic strength (the wand next to the SDR effect's %, ADR 0006)
// On or off for each photo and effect; on unless the strength was set by hand (choice.manual).
// On: the strength is the one Rust finds for the photo. In a wanted choice, sdr null = that one.

const isAuto = (c) => !!c.method && !(plain(c.method) in c.manual);
/** The choice with this strength, set by hand for its effect. */
const byHand = (c, v) => (c.method ? { ...c, sdr: v, manual: { ...c.manual, [plain(c.method)]: v } } : { ...c, sdr: 0 });
/** The choice with its effect on automatic. */
function byAuto(c) {
  if (!c.method) return c;
  const manual = { ...c.manual };
  delete manual[plain(c.method)];
  return { ...c, sdr: null, manual };
}
/** The choice with another effect: at the strength set by hand for it, else automatic. */
const withMethod = (c, m) => (m === 'camera' ? { ...c, method: null, sdr: 0 } : { ...c, method: m, sdr: c.manual[m] ?? null });

const autos = new Map();  // `photo/effect` -> promise of the % (this folder)
let autoBusy = 0;
function autoStrengths(i, methods) {
  const key = (m) => `${i}/${m}`;
  const missing = methods.filter((m) => !autos.has(key(m)));
  if (missing.length) {
    const all = invoke('auto_strengths', { index: i, methods: missing });
    missing.forEach((m, k) => {
      const p = all.then((r) => r[k]);
      autos.set(key(m), p);
      p.catch(() => { if (autos.get(key(m)) === p) autos.delete(key(m)); });  // asked again next time
    });
  }
  return Promise.all(methods.map((m) => autos.get(key(m))));
}

/**
 * setChoices for wanted choices whose strength may be automatic: finds those first, so that the
 * change is one save and one step of the history. A photo whose effect is changed in the meantime
 * is left alone.
 */
async function applyChoices(indices, make) {
  const session = S.id;
  const wanted = indices.map((i) => {
    const f = S.files[i], c = make(f.choice);
    // (a change of the HDR strength alone does not disturb an effect being worked out)
    if (!sameState({ ...f.choice, hdr: 0 }, { ...c, hdr: 0 })) f.seq++;
    return { i, seq: f.seq, c };
  });
  const found = new Map();
  const queue = wanted.filter((w) => w.c.sdr === null);
  const total = queue.length;
  let error = null;
  if (total) {
    let n = 0;
    // two at a time: each decodes a full-size photo
    const worker = async () => {
      for (let w = queue.shift(); w && S.id === session; w = queue.shift()) {
        try { found.set(w.i, (await autoStrengths(w.i, [plain(w.c.method)]))[0]); } catch (e) { error = e; }
        if (total > 1 && S.id === session) toast(`自動調整中… ${++n} / ${total}枚`);
      }
    };
    autoBusy++;
    renderAuto();
    updateCounts();
    await Promise.all([worker(), worker()]);
    autoBusy--;
    updateCounts();
    if (S.id !== session) return false;
  }
  const fits = wanted.filter((w) => S.files[w.i].seq === w.seq && (w.c.sdr !== null || found.has(w.i))).map((w) => w.i);
  const ok = await setChoices(fits, (c, i) => { const w = make(c); return w.sdr === null ? { ...w, sdr: found.get(i) } : w; });
  if (S.id !== session) return false;
  if (error) {
    if (sel >= 0) renderDetail();
    message('自動調整できない写真がありました', esc(String(error)));
  } else if (ok && total > 1) toast(`${total}枚を写真ごとに自動調整しました`);
  renderAuto();
  return ok && !error;
}

function renderAuto() {
  const f = S?.files[sel];
  const b = $('b-auto');
  const usable = !!f?.status?.ok && !!f.choice.method;
  const on = usable && isAuto(f.choice);
  b.disabled = !usable;
  b.classList.toggle('on', on);
  b.classList.toggle('busy-auto', autoBusy > 0);
  b.setAttribute('aria-pressed', String(on));
  b.title = `効果の強さの自動調整：${on ? 'オン' : 'オフ'}（この写真のこの効果だけ。スライダーを動かすとオフになります）`;
}
// the other way round for the shown photo; the rest of the selection follows it
$('b-auto').onclick = () => {
  const on = isAuto(S.files[sel].choice);
  change(on ? (c) => byHand(c, c.sdr) : byAuto);
};

for (const id of Object.keys(SLIDERS)) {
  const el = $(id);
  const input = el.querySelector('input');
  const ticks = el.querySelector('.ticks');
  for (const t of TICKS) {
    const b = document.createElement('button');
    b.className = 'tick' + (t === 100 ? ' orig' : '');
    b.style.left = `${(t / 125) * 100}%`;
    b.innerHTML = t === 100 && id === 'sl-hdr' ? '100<span class="sub">元</span>' : String(t);
    b.onclick = () => { if (!input.disabled) { setSlider(id, t, false); SLIDERS[id].commit(t); } };
    ticks.appendChild(b);
  }
  let timer = 0;
  input.addEventListener('input', () => {
    el.dataset.dragging = '1';
    const v = sliderValue(id, input.value);
    el.querySelector('output').textContent = pct(v);
    el.style.setProperty('--fill', `${(v / 125) * 100}%`);
    clearTimeout(timer);
    // the GPU redraws at once; the image path asks Rust, so it waits for the slider to rest
    if (gpu.on) SLIDERS[id].preview(v);
    else timer = setTimeout(() => SLIDERS[id].preview(v), 120);
  });
  input.addEventListener('change', () => {
    clearTimeout(timer);
    el.dataset.dragging = '';
    const v = sliderValue(id, input.value);
    input.value = v;
    SLIDERS[id].commit(v);
  });
  // give the arrow keys back to the thumbnail list after using the mouse
  input.addEventListener('pointerup', () => setTimeout(() => input.blur(), 0));
}

// Effect cards of the shown image. They are made once per image and every thumbnail is asked for
// at once, so each appears as soon as Rust has it; the ranking only reorders them (ADR 0017).
let cards = { key: '', map: new Map(), left: 0 };
function renderMethods() {
  const el = $('methods');
  const f = S.files[sel];
  if (!f || !f.status || !f.status.ok) { el.innerHTML = ''; cards.key = ''; return; }
  const key = `${S.id}/${sel}`;
  if (cards.key !== key) {
    cards = { key, map: new Map(), left: METHOD_ORDER.length, order: null };
    const i = sel;
    // the shown effect first (the preview waits for it), then the rest together
    const first = plain(f.choice.method) || 'camera';
    const later = [];
    for (const m of METHOD_ORDER) {
      const b = document.createElement('button');
      b.className = 'method wait';
      // square thumbnail (cropped), the effect's name in the middle
      b.innerHTML = `<div class="mimg"><img alt=""></div><span class="rank"></span>
        <div class="mtext"><span class="mname"></span><span class="msub"></span></div>`;
      b.querySelector('.mname').textContent = METHODS[m].name;
      b.querySelector('.msub').textContent = METHODS[m].sub;
      const im = b.querySelector('img');
      im.onload = im.onerror = () => {
        b.classList.remove('wait');
        if (cards.key !== key) return;
        if (m === first) later.forEach((go) => go());
        if (--cards.left === 0) { requestHiRes(); prefetchNext(i); warmAuto(i); }
      };
      const go = () => { im.src = `${BASE}sdr/${S.id}/${i}/${m}/${m === 'camera' ? 0 : 100}`; };
      if (m === first) afterReady(go); else later.push(go);
      b.onmouseleave = endHover;
      cards.map.set(m, b);
    }
    el.replaceChildren();
  }
  let order;
  if (ranked(sortMode)) order = ranking ? ranking.map((r) => r.method) : METHOD_ORDER;
  else order = cards.order ||= localOrder();
  const uses = sortMode === 'usage' ? usageCounts() : null;
  order.forEach((m, k) => {
    const b = cards.map.get(m);
    if (!b) return;
    b.classList.toggle('on', (plain(f.choice.method) || 'camera') === m);
    b.querySelector('.rank').textContent = ranking && ranked(sortMode) ? k + 1 : '';
    b.title = !ranked(sortMode) ? (uses ? `${uses[m] || 0}枚で使用` : '')
      : !ranking ? ''
      : sortMode === 'structure' ? `構造の一致 ${ranking[k].q.toFixed(3)}（1に近いほど似ている）`
      : `HDRとの差 ${(-ranking[k].q * 1000).toFixed(1)}（小さいほど似ている）`;
    // another image of the selection keeps its own strength when it already has this effect
    b.onclick = () => {
      endHover();
      cards.map.forEach((x) => x.classList.toggle('on', x === b));  // at once, also when the strength takes a moment
      change((c) => withMethod(c, m));
    };
    // hovering shows the effect in the SDR view; leaving goes back to the current choice
    b.onmouseenter = () => startHover(sel, m);
    if (el.children[k] !== b) el.insertBefore(b, el.children[k] || null);
  });
  revealMethod();
  updateMethodArrows();
}

// ---- effect row: one line, scrolled one thumbnail at a time
function cardWidth() {
  const c = $('methods').firstElementChild;
  return c ? c.getBoundingClientRect().width : 96;
}
function updateMethodArrows() {
  const el = $('methods');
  $('m-prev').hidden = el.scrollLeft <= 1;
  $('m-next').hidden = el.scrollLeft + el.clientWidth >= el.scrollWidth - 1;
}
function scrollMethods(dir) {
  const el = $('methods'), w = cardWidth();
  el.scrollTo({ left: (Math.round(el.scrollLeft / w) + dir) * w });
}
/** Scroll so the chosen (or given) thumbnail is fully visible. */
function revealMethod(b = $('methods').querySelector('.method.on')) {
  if (!b) return;
  const el = $('methods'), w = cardWidth();
  const x = b.offsetLeft;
  if (x < el.scrollLeft) el.scrollTo({ left: x });
  else if (x + w > el.scrollLeft + el.clientWidth) el.scrollTo({ left: Math.ceil((x + w - el.clientWidth) / w) * w });
}
const sortSel = $('m-sort');
for (const [k, label] of Object.entries(SORTS)) sortSel.add(new Option(label, k));
sortSel.value = sortMode;
sortSel.onchange = () => {
  sortMode = sortSel.value;
  localStorage.setItem('h2s.methodSort', sortMode);
  sortSel.blur();
  if (sel < 0 || !S) return;
  ranking = null;
  cards.order = null;
  renderMethods();
  prepare();
};

$('m-prev').onclick = () => scrollMethods(-1);
$('m-next').onclick = () => scrollMethods(1);
$('methods').addEventListener('scroll', updateMethodArrows);
new ResizeObserver(updateMethodArrows).observe($('methods'));

// which list the ← → keys work on: the thumbnail list (images) or the effect row (effects)
let keyScope = 'grid';
function setKeyScope(k) {
  keyScope = k;
  $('methods-row').classList.toggle('active', k === 'methods');
}
document.addEventListener('pointerdown', (e) => {
  if (e.target.closest('#methods-row')) setKeyScope('methods');
  // (with the thumbnails hidden, a click on the photo gives the keys back to the photos)
  else if (e.target.closest('#grid-pane') || (!gridShown() && e.target.closest('.frame'))) setKeyScope('grid');
}, true);

// once the shown image is complete, get the next one in display order ready (Rust, in the background)
function prefetchNext(i) {
  const next = order[order.indexOf(i) + 1];
  if (next === undefined || !S.files[next].status?.ok || (S.files[next].choice.trashed && !trashOpen)) return;
  invoke('prefetch', { index: next, hdr: S.files[next].choice.hdr, sort: ranked(sortMode) ? sortMode : 'none' }).catch(() => {});
}

// the shown photo's automatic strengths, ready before an effect is chosen
function warmAuto(i) {
  if (S.files[i]?.status?.ok) autoStrengths(i, METHOD_ORDER.filter((m) => m !== 'camera')).catch(() => {});
}

/**
 * A change made in the detail. It goes to every selected image (ADR 0016): only the fields the
 * change touches, so each image keeps the rest of its own choice. patch: object, or a function
 * of an image's current choice giving the fields to change.
 */
function change(patch) {
  const targets = picked.has(sel) ? [...picked].filter((i) => i === sel || !S.files[i].status || S.files[i].status.ok) : [sel];
  return applyChoices(targets, (c) => ({ ...c, ...(typeof patch === 'function' ? patch(c) : patch) }));
}

/**
 * Give images a choice (optimistic; restored when saving fails). next: the same choice for all,
 * or a function of an image's current choice. One save for images that end up with the same choice.
 */
async function setChoices(indices, next, { record = true } = {}) {
  const make = typeof next === 'function' ? next : () => next;
  const prev = new Map(indices.map((i) => [i, { ...S.files[i].choice }]));
  const want = new Map();
  for (const i of indices) {
    const c = { ...make(prev.get(i), i) };
    if (!c.method) c.sdr = 0;
    if (!sameState(prev.get(i), c)) want.set(i, c);
    // a newer effect or strength: an automatic one still being worked out is dropped
    if (!sameState({ ...prev.get(i), hdr: 0 }, { ...c, hdr: 0 })) S.files[i].seq++;
  }
  const todo = [...want.keys()];
  if (!todo.length) return true;
  // one step of the history (undo / redo replay theirs without recording)
  const step = record ? { before: new Map(todo.map((i) => [i, prev.get(i)])), after: new Map(want) } : null;
  if (step) pushHistory(step);
  const moved = todo.some((i) => groupKey(prev.get(i)) !== groupKey(want.get(i)));
  const refresh = () => {
    todo.forEach((i) => updateTile(i));
    if (todo.includes(sel)) renderDetail();
    updateCounts();
    if (moved) regroup();
  };
  todo.forEach((i) => { S.files[i].choice = { ...want.get(i) }; });
  // the shown photo went to the trash: go on with its neighbor
  const neighbor = want.get(sel)?.trashed && !prev.get(sel).trashed ? keptNeighbor(sel) : -1;
  refresh();
  if (neighbor >= 0) select(neighbor);
  const batches = new Map();  // same choice -> indices
  for (const i of todo) {
    if (sameSettings(prev.get(i), want.get(i))) continue;
    const k = JSON.stringify(want.get(i));
    if (!batches.has(k)) batches.set(k, []);
    batches.get(k).push(i);
  }
  const failed = [];
  let error = null;
  await Promise.all([...batches.values()].map(async (ix) => {
    try {
      await invoke('set_choices', { indices: ix, choice: want.get(ix[0]), manual: want.get(ix[0]).manual });
    } catch (e) {
      failed.push(...ix);
      error = e;
    }
  }));
  for (const trashed of [true, false]) {
    const ix = todo.filter((i) => want.get(i).trashed === trashed && prev.get(i).trashed !== trashed && !failed.includes(i));
    if (!ix.length) continue;
    try { await invoke('set_trashed', { indices: ix, trashed }); } catch (e) { failed.push(...ix); error = e; }
  }
  if (failed.length) {
    failed.forEach((i) => { S.files[i].choice = prev.get(i); });
    refresh();
    if (step) dropHistory(step, failed);
    message('設定を保存できませんでした', esc(String(error)));
  }
  if (failed.length < todo.length) saveUsage();
  if (todo.includes(sel) && !failed.includes(sel) && want.get(sel).hdr !== prev.get(sel).hdr) {
    ranking = null;
    renderMethods();
    prepare();
  }
  return !failed.length;
}

// ------------------------------------------------------------------ trash group
// Photos moved to the trash go to a group of their own at the end of the list and are left out of
// the export. It is only a mark: the photo files are not touched, and the settings are kept.

const selection = () => (!S || sel < 0 ? [] : picked.has(sel) ? [...picked] : [sel]);
const trashTargets = () => selection().filter((i) => !S.files[i].choice.trashed);
const restoreTargets = () => selection().filter((i) => S.files[i].choice.trashed);

/** The photo to show after i went to the trash: the next one in the list that stays, else the one before. */
function keptNeighbor(i) {
  const pos = order.indexOf(i);
  const ahead = order.slice(pos + 1), before = order.slice(0, pos).reverse();
  const stays = (k) => !S.files[k].choice.trashed;
  return [...ahead, ...before].find((k) => stays(k) && isShown(k)) ?? order.find(stays) ?? -1;
}
async function moveToTrash() {
  const ix = trashTargets();
  if (ix.length && await setChoices(ix, (c) => ({ ...c, trashed: true }))) toast(`${ix.length}枚をゴミ箱に移動しました（${isMac ? '⌘Z' : 'Ctrl+Z'} で取り消し）`);
}
async function restoreFromTrash() {
  const ix = restoreTargets();
  if (ix.length && await setChoices(ix, (c) => ({ ...c, trashed: false }))) toast(`${ix.length}枚をゴミ箱から戻しました`);
}
/** All photos, without the ones in the trash (or only those, when one of them is shown). */
function selectAll() {
  const inTrash = !!S.files[sel].choice.trashed;
  picked = new Set(order.filter((i) => !!S.files[i].choice.trashed === inTrash));
  select(sel, 'keep');
}

// ------------------------------------------------------------------ copy / paste settings
// ⌘C (or the right-click menu) copies the shown photo's choice; ⌘V gives it to every selected
// photo (one step of the history). Kept in the app (not the system clipboard), also across folders.

let clip = null;  // copied choice {hdr, method, sdr, manual}

/** The photos a paste goes to: the selection (photos that cannot be converted are left out). */
function pasteTargets() {
  if (!S || sel < 0) return [];
  return (picked.has(sel) ? [...picked] : [sel]).filter((i) => !S.files[i].status || S.files[i].status.ok);
}
function copySettings() {
  const f = S.files[sel];
  if (!f?.status?.ok) return;
  clip = { ...f.choice };
  updateMenu();
  toast(`設定をコピーしました（${choiceLabel(clip)}）`);
}
async function pasteSettings() {
  const targets = pasteTargets();
  if (!clip || !targets.length) return;
  const c = { ...clip };
  // an automatic strength is pasted as automatic: each photo gets its own
  const paste = (own) => {
    const to = { ...own, hdr: c.hdr, method: c.method };
    return isAuto(c) ? byAuto(to) : byHand(to, c.sdr);
  };
  if (await applyChoices(targets, paste)) toast(`${targets.length}枚に設定をペーストしました（${choiceLabel(c)}）`);
}
function choiceLabel(c) {
  const m = c.method ? `${METHODS[plain(c.method)]?.name ?? plain(c.method)} ${isAuto(c) ? '自動' : `${c.sdr}%`}` : 'カメラのSDR';
  return `HDR ${c.hdr}%・${m}`;
}

/** Right click on a tile: a tile outside the selection is selected alone first (as in Finder). */
function tileContextMenu(e, i) {
  e.preventDefault();
  if (drag || !$('modal').hidden) return;
  if (!picked.has(i)) select(i);
  const en = menuEnabled();
  invoke('tile_menu', { copy: !!en.copy, paste: !!en.paste, pasteCount: pasteTargets().length, trashCount: trashTargets().length, restoreCount: restoreTargets().length }).catch(() => {});
}

let toastTimer = 0;
function toast(text) {
  const t = $('toast');
  t.textContent = text;
  t.hidden = false;
  t.classList.remove('out');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    t.classList.add('out');
    toastTimer = setTimeout(() => { t.hidden = true; }, 300);
  }, 1800);
}

// ------------------------------------------------------------------ undo / redo
// Every change of choices (detail, reset, drag to a group; several images at once) is one step.
// Kept until another folder is opened; a new change after undoing drops the steps undone.

const HISTORY_MAX = 200;
const history = { done: [], undone: [] };
let historyQueue = Promise.resolve();  // undo / redo one after another (each waits for its save)

function pushHistory(step) {
  history.done.push(step);
  if (history.done.length > HISTORY_MAX) history.done.shift();
  history.undone = [];
  updateHistoryButtons();
}
/** A save failed: those images did not change, so the step does not cover them. */
function dropHistory(step, failed) {
  failed.forEach((i) => { step.before.delete(i); step.after.delete(i); });
  if (!step.after.size) {
    const k = history.done.lastIndexOf(step);
    if (k >= 0) history.done.splice(k, 1);
  }
  updateHistoryButtons();
}
function clearHistory() {
  history.done = [];
  history.undone = [];
  updateHistoryButtons();
}
function updateHistoryButtons() {
  $('d-undo').disabled = !history.done.length;
  $('d-redo').disabled = !history.undone.length;
  updateMenu();
}

/** Undo (back = true) or redo the last step. The images it changes are shown and selected. */
function travel(back) {
  historyQueue = historyQueue.then(async () => {
    const from = back ? history.done : history.undone;
    const to = back ? history.undone : history.done;
    const step = from.pop();
    if (!step) return;
    updateHistoryButtons();
    const target = back ? step.before : step.after;
    const ix = [...target.keys()];
    if (!ix.includes(sel)) {
      const first = order.find((k) => target.has(k)) ?? ix[0];
      picked = new Set(ix);
      select(first, 'keep');
    }
    const ok = await setChoices(ix, (_, i) => target.get(i), { record: false });
    (ok ? to : from).push(step);
    updateHistoryButtons();
  });
}

// ------------------------------------------------------------------ export

// The export button opens a dialog for the conditions and the destination (ADR 0011); they are
// saved in the settings file and offered again next time.
function exportDialog() {
  const o = { output: S.output, only_changed: S.only_changed, export_sdr: S.export_sdr, exact_hdr: S.exact_hdr };
  const chk = (id, label, sub) => `<label class="check"><input type="checkbox" id="${id}"><span>${label}<small>${sub}</small></span></label>`;
  message('書き出し', `
    <p class="ex-label">書き出し先</p>
    <div class="ex-dest"><span class="ex-path" id="ex-path"><bdi dir="ltr"></bdi></span><button id="ex-change">変更…</button></div>
    <div class="ex-checks">
      ${chk('ex-only', '変更した画像だけ書き出す', '初期値のままの画像は書き出しません（一度書き出した画像は対象のまま）')}
      ${chk('ex-sdr', 'SDR画像も書き出す', '書き出し先の「SDR」フォルダに、ゲインマップのない普通のJPEGも書き出します')}
      ${chk('ex-exact', 'HDRを厳密に再現する', 'ゲインマップをフル解像度で保存します。ファイルは1.5〜2倍ほど大きくなります')}
    </div>
    <p class="ex-count" id="ex-count"></p>`,
  [['キャンセル', null], ['書き出す', () => startExport(o, false), true]]);
  const go = $('m-buttons').lastChild;
  const refresh = () => {
    $('ex-path').firstChild.textContent = o.output;
    $('ex-path').title = o.output;
    const n = S.files.filter((f) => needsExport(f, o)).length;
    const trashed = S.files.filter((f) => f.choice.trashed).length;
    $('ex-count').textContent = (n ? `${n}枚を書き出します。` : '書き出す画像はありません（すべて書き出し済みです）。')
      + (trashed ? `ゴミ箱の${trashed}枚は書き出しません。` : '');
    go.disabled = n === 0;
  };
  for (const [id, key] of [['ex-only', 'only_changed'], ['ex-sdr', 'export_sdr'], ['ex-exact', 'exact_hdr']]) {
    $(id).checked = o[key];
    $(id).onchange = (e) => { o[key] = e.target.checked; refresh(); };
  }
  $('ex-change').onclick = async () => {
    const p = await invoke('pick_folder');
    if (p) { o.output = p; refresh(); }
  };
  refresh();
}

async function startExport(o, overwrite) {
  let r;
  try {
    r = await invoke('export_start', { opts: { ...o, overwrite } });
  } catch (e) {
    return message('書き出せません', esc(String(e)));
  }
  // the dialog's choices are now the saved ones
  Object.assign(S, { output: o.output, only_changed: o.only_changed, export_sdr: o.export_sdr, exact_hdr: o.exact_hdr });
  S.files.forEach((_, i) => updateTile(i));
  updateCounts();
  if (!r.started) {
    return message('上書きの確認',
      `<p>書き出し先に、同じ名前のファイルが ${r.conflicts.length} 個あります。上書きしますか？</p>${list(r.conflicts)}`,
      [['キャンセル', null], ['上書きする', () => startExport(o, true), true]]);
  }
  exporting = true;
  cancelling = false;
  $('b-cancel').disabled = false;
  $('export-area').hidden = true;
  $('progress-area').hidden = false;
  progress({ done: 0, total: r.total, current: null });
}

function progress(p) {
  if (cancelling) return;
  $('bar-fill').style.width = `${p.total ? (100 * p.done) / p.total : 0}%`;
  $('progress-text').textContent = `書き出し中 ${p.done} / ${p.total}` + (p.current ? `　${p.current}` : '');
}

function exportDone(r) {
  exporting = false;
  cancelling = false;
  $('export-area').hidden = false;
  $('progress-area').hidden = true;
  updateCounts();
  const lines = [];
  if (r.cancelled) lines.push('<p>途中で中止しました。書き出し途中のファイルは残っていません。</p>');
  const parts = [];
  if (r.converted) parts.push(`変換 ${r.converted}枚`);
  if (r.rewritten) parts.push(`HDRの強さだけ変更 ${r.rewritten}枚`);
  if (r.copied) parts.push(`そのままコピー ${r.copied}枚`);
  lines.push(`<p>${parts.join('、') || '書き出した画像はありません'}</p>`);
  if (r.unsupported.length) lines.push(`<p>変換できない画像は、そのままコピーしました：</p>${list(r.unsupported.map(([n, e]) => `${n}：${e}`))}`);
  if (r.failed.length) lines.push(`<p>書き出せなかった画像：</p>${list(r.failed.map(([n, e]) => `${n}：${e}`))}`);
  message(r.cancelled ? '書き出しを中止しました' : '書き出しが終わりました', lines.join(''));
}

// ------------------------------------------------------------------ modal

function esc(s) {
  return s.replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
}

function list(items, max = 12) {
  const shown = items.slice(0, max).map((x) => `<li>${esc(String(x))}</li>`).join('');
  return `<ul>${shown}${items.length > max ? `<li>ほか ${items.length - max}件</li>` : ''}</ul>`;
}

/** buttons: [label, action|null, primary?] */
function message(title, html, buttons = [['OK', null, true]]) {
  checking = null;  // another dialog took the place of 「確認しています」: its result is not shown
  $('m-title').textContent = title;
  $('m-body').innerHTML = html;
  const box = $('m-buttons');
  box.innerHTML = '';
  for (const [label, action, primary] of buttons) {
    const b = document.createElement('button');
    b.textContent = label;
    if (primary) b.className = 'primary';
    b.onclick = () => {
      $('modal').hidden = true;
      if (action) action();
      if (updating && $('modal').hidden) showUpdating();  // back to the progress of the update
    };
    box.appendChild(b);
  }
  $('modal').hidden = false;
  box.lastChild.focus();
}

// ------------------------------------------------------------------ layout (panels shown, thumbnail panel width)

const LAYOUT_KEY = 'h2s.layout';
const LAYOUT_DEFAULT = { w: 480, panels: 'both' };
// panels: 'both', 'grid' (thumbnails only) or 'detail' (the photo only)
let layout = { ...LAYOUT_DEFAULT, ...JSON.parse(localStorage.getItem(LAYOUT_KEY) || '{}') };
if (!['both', 'grid', 'detail'].includes(layout.panels)) layout.panels = 'both';
const detailShown = () => layout.panels !== 'grid';
const gridShown = () => layout.panels !== 'detail';

function applyLayout() {
  // keep the detail view usable: clamp to the window size (only for display; the saved width is kept)
  const w = Math.round(Math.max(230, Math.min(layout.w, innerWidth - 640)));
  $('app').style.setProperty('--grid-w', `${w}px`);
  $('app').dataset.panels = layout.panels;
  $('p-detail').setAttribute('aria-pressed', String(detailShown()));
  $('p-detail').title = `メインパネルを${detailShown() ? '隠す（サムネイル一覧だけにする）' : '表示'}（${isMac ? '⌥⌘2' : 'Ctrl+Alt+2'}）`;
  localStorage.setItem(LAYOUT_KEY, JSON.stringify(layout));
  if (sel >= 0 && tiles[sel]) tiles[sel].scrollIntoView({ block: 'nearest' });
}

/** Show or hide a panel ('grid' or 'detail'). Hiding the only one shown brings up the other. */
function togglePanel(which) {
  const other = which === 'grid' ? 'detail' : 'grid';
  const hadDetail = detailShown();
  if (hadDetail) showDefault(false);
  layout.panels = layout.panels === 'both' || layout.panels === which ? other : 'both';
  setKeyScope('grid');  // the arrow keys go to the photos again
  applyLayout();
  if (S && sel >= 0 && detailShown() && !hadDetail) {
    // what was skipped while it was hidden
    ranking = null;
    waitReady(`${S.id}/${sel}`);
    renderDetail();
    afterReady(prepare);
  }
  updateMenu();
}
$('p-grid').setAttribute('aria-pressed', 'true');
$('p-grid').title = `サムネイル一覧を隠す（${isMac ? '⌥⌘1' : 'Ctrl+Alt+1'}）`;
$('p-back').title = `サムネイル一覧を表示（${isMac ? '⌥⌘1' : 'Ctrl+Alt+1'}）`;
$('p-grid').onclick = $('p-back').onclick = () => togglePanel('grid');
$('p-detail').onclick = () => togglePanel('detail');

$('split').addEventListener('pointerdown', (e) => {
  const split = $('split');
  e.preventDefault();
  const start = { x: e.clientX, w: $('grid-pane').getBoundingClientRect().width };
  split.setPointerCapture(e.pointerId);
  split.classList.add('drag');
  document.body.classList.add('resizing');
  split.onpointermove = (m) => {
    layout.w = Math.max(230, Math.min(start.w + (m.clientX - start.x), innerWidth - 640));
    applyLayout();
  };
  split.onpointerup = () => {
    split.onpointermove = null;
    split.classList.remove('drag');
    document.body.classList.remove('resizing');
  };
});
$('split').addEventListener('dblclick', () => { layout.w = LAYOUT_DEFAULT.w; applyLayout(); });
addEventListener('resize', applyLayout);
applyLayout();

// ------------------------------------------------------------------ wiring

$('welcome-open').onclick = () => pickAndOpen();
$('b-open').onclick = () => pickAndOpen();
$('b-export').onclick = () => exportDialog();
$('b-cancel').onclick = () => {
  cancelling = true;
  $('b-cancel').disabled = true;
  $('progress-text').textContent = '中止しています…（今の画像が終わったら止まります）';
  invoke('export_cancel');
};
$('d-reset').onclick = () => change({ ...DEFAULT, manual: {} });
$('d-undo').onclick = () => travel(true);
$('d-redo').onclick = () => travel(false);
$('d-undo').title = isMac ? '取り消す（⌘Z）' : '取り消す（Ctrl+Z）';
$('d-redo').title = isMac ? 'やり直す（⇧⌘Z）' : 'やり直す（Ctrl+Y）';
updateHistoryButtons();
// ------------------------------------------------------------------ viewer: zoom / pan, both sides in sync
// view.s = CSS px per image px; (u, v) = image point (0..1) at the center of the frames.
// The two frames always have the same size, so one state drives both.

const view = { fit: true, s: 1, u: 0.5, v: 0.5 };
let img = { w: 0, h: 0 };   // size of the original (the HDR image is the original file)
let geo = null;            // last layout: frame size, image position and size

const frames = () => [$('hdr-img').parentElement, $('sdr-img').parentElement];
const dpr = () => window.devicePixelRatio || 1;

// side by side or one above the other: whichever shows the image larger
function chooseLayout() {
  const c = $('compare');
  if (overlay) { c.classList.remove('stacked'); return; }
  const fig = c.querySelector('figure');
  const fr = frames()[0];
  const chromeH = fig.clientHeight - fr.clientHeight;   // caption + slider
  const cs = getComputedStyle(c);
  const gap = parseFloat(cs.columnGap) || 10;
  const W = c.clientWidth, H = c.clientHeight;
  const fitIn = (w, h) => Math.min(w / img.w, h / img.h);
  const side = fitIn((W - gap) / 2, H - chromeH);
  const stack = fitIn(W, (H - gap) / 2 - chromeH);
  c.classList.toggle('stacked', stack > side * 1.02);
}

function applyView() {
  if (!img.w || !S || sel < 0 || !detailShown()) return;
  chooseLayout();
  const fr = frames()[0];
  const fw = fr.clientWidth, fh = fr.clientHeight;
  if (!fw || !fh) return;  // hidden: the zoom and position are kept
  const fitS = Math.min(fw / img.w, fh / img.h);
  if (view.fit || view.s <= fitS * 1.001) { view.fit = true; view.s = fitS; view.u = 0.5; view.v = 0.5; }
  view.s = Math.min(view.s, 8 / dpr());
  const w = img.w * view.s, h = img.h * view.s;
  const place = (size, frame, c) => (size <= frame ? (frame - size) / 2 : Math.min(0, Math.max(frame - size, frame / 2 - c * size)));
  const x = place(w, fw, view.u), y = place(h, fh, view.v);
  view.u = (fw / 2 - x) / w;
  view.v = (fh / 2 - y) / h;
  geo = { fw, fh, x, y, w, h, fitS };
  for (const el of [$('hdr-img'), $('sdr-img')]) {
    el.style.width = `${w}px`;
    el.style.height = `${h}px`;
    el.style.transform = `translate(${x}px, ${y}px)`;
  }
  placeDivider();
  const z = Math.round(view.s * dpr() * 100);
  $('z-label').textContent = `${z}%`;
  $('z-fit').classList.toggle('on', view.fit);
  $('z-100').classList.toggle('on', !view.fit && Math.abs(view.s * dpr() - 1) < 0.005);
  frames().forEach((f) => f.classList.toggle('pannable', !view.fit));
  placeToolbar();
  requestHiRes();
}

// shown while the pointer moves over the preview; fades out after a while without movement
let tbTimer = 0;
let tbQuiet = null;  // where the preview was clicked: stays hidden until the pointer moves away from it
function hideToolbar() {
  clearTimeout(tbTimer);
  $('toolbar').classList.remove('show');
}
function showToolbar(e) {
  if (e && e.type === 'pointermove') {
    if (e.buttons) return;  // panning, dragging the divider
    if (tbQuiet && Math.hypot(e.clientX - tbQuiet.x, e.clientY - tbQuiet.y) < 24) return;
    tbQuiet = null;
  }
  const tb = $('toolbar');
  tb.classList.add('show');
  clearTimeout(tbTimer);
  if (tb.matches(':hover') || holdingDefault) return;  // kept while in use
  tbTimer = setTimeout(() => tb.classList.remove('show'), 1800);
}
$('compare').addEventListener('pointermove', showToolbar);
// a click on the preview puts the toolbar away (the photo is what is being looked at)
$('compare').addEventListener('pointerdown', (e) => {
  if (e.target.closest('#toolbar') || e.target.closest('.slider')) return;
  tbQuiet = { x: e.clientX, y: e.clientY };
  hideToolbar();
});
$('compare').addEventListener('pointerleave', () => {
  tbQuiet = null;
  clearTimeout(tbTimer);
  tbTimer = setTimeout(() => $('toolbar').classList.remove('show'), 400);
});
$('toolbar').addEventListener('pointerenter', () => clearTimeout(tbTimer));
$('toolbar').addEventListener('pointerleave', () => showToolbar());

/** Floating toolbar: centered under the visible photo frame(s), just inside their bottom edge. */
function placeToolbar() {
  const tb = $('toolbar');
  const shown = frames().filter((f) => f.offsetWidth > 0);
  if (!shown.length) return;
  const c = $('compare').getBoundingClientRect();
  const rs = shown.map((f) => f.getBoundingClientRect());
  const left = Math.min(...rs.map((r) => r.left)), right = Math.max(...rs.map((r) => r.right));
  const bottom = Math.max(...rs.map((r) => r.bottom));
  tb.style.left = `${(left + right) / 2 - c.left}px`;
  tb.style.top = `${bottom - c.top - tb.offsetHeight - 14}px`;
}

/** Zoom to scale s keeping the image point under frame position (px, py) in place. */
function zoomAt(s, px = geo?.fw / 2, py = geo?.fh / 2) {
  if (!geo) return;
  const iu = (px - geo.x) / geo.w, iv = (py - geo.y) / geo.h;
  const ns = Math.max(geo.fitS, Math.min(s, 8 / dpr()));
  const w = img.w * ns, h = img.h * ns;
  view.fit = ns <= geo.fitS * 1.001;
  view.s = ns;
  view.u = (geo.fw / 2 - (px - iu * w)) / w;
  view.v = (geo.fh / 2 - (py - iv * h)) / h;
  applyView();
}
const fitView = () => { view.fit = true; applyView(); };
const zoomStep = (k) => zoomAt((geo ? geo.w / img.w : 1) * k);

// zoomed beyond the preview's own pixels: swap in the full-resolution SDR (made on demand)
let hiTimer = 0;
function requestHiRes() {
  clearTimeout(hiTimer);
  hiTimer = setTimeout(() => {
    if (gpu.on) { gpuHiRes(); return; }
    const el = $('sdr-img');
    if (hovering || !geo || !el.dataset.full || el.dataset.hi === el.dataset.full || !el.naturalWidth) return;
    if (geo.w * dpr() <= el.naturalWidth * 1.05) return;
    const want = el.dataset.full;
    el.dataset.hi = want;
    $('sdr-busy').textContent = '高解像度を作成中…';
    $('sdr-busy').hidden = false;
    const pre = new Image();
    pre.onload = () => {
      if (el.dataset.hi !== want) return;
      el.onload = null;
      el.src = want;
      $('sdr-busy').hidden = true;
    };
    pre.onerror = () => { if (el.dataset.hi === want) $('sdr-busy').hidden = true; };
    pre.src = want;
  }, 350);
}

// ------------------------------------------------------------------ default button
// While held, both views show the defaults: the original HDR (strength 100 %) and the camera SDR.

function showDefault(on) {
  if (holdingDefault === on || (on && !detailShown()) || sel < 0 || !S.files[sel].status?.ok) return;
  holdingDefault = on;
  const c = S.files[sel].choice;
  $('d-default').classList.toggle('on', on);
  $('lbl-hdr').textContent = on ? 'HDR（デフォルト）' : 'HDR';
  $('lbl-sdr').textContent = on ? 'SDR（デフォルト）' : 'SDR';
  const k = on ? 100 : c.hdr;
  if (gpu.on) { gpu.k = k; gpuDraw(); } else $('hdr-img').src = `${BASE}hdr/${S.id}/${sel}/${k}`;
  clearTimeout(hoverTimer);
  hovering = on ? { ...c, method: null, sdr: 0 } : null;
  setSdrImage(hovering || c);
  if (!on) showToolbar();  // the fade-out starts again
  updateMenu();
}
/** Leave the default view without redrawing (another image is about to be shown). */
function endDefault() {
  if (!holdingDefault) return;
  holdingDefault = false;
  $('d-default').classList.remove('on');
  $('lbl-hdr').textContent = 'HDR';
  $('lbl-sdr').textContent = 'SDR';
  updateMenu();
}
{
  const b = $('d-default');
  b.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    b.setPointerCapture(e.pointerId);
    showDefault(true);
  });
  for (const ev of ['pointerup', 'pointercancel', 'lostpointercapture']) b.addEventListener(ev, () => showDefault(false));
  window.addEventListener('blur', () => showDefault(false));
  // D key: the defaults while it is held
  document.addEventListener('keydown', (e) => {
    if (e.key.toLowerCase() !== 'd' || e.metaKey || e.ctrlKey || e.altKey || e.repeat) return;
    if (!S || !$('modal').hidden || (e.target.tagName === 'INPUT' && e.target.type !== 'range')) return;
    e.preventDefault();
    showDefault(true);
  });
  document.addEventListener('keyup', (e) => { if (e.key.toLowerCase() === 'd') showDefault(false); });
}

// ------------------------------------------------------------------ GPU viewer (ADR 0004)
// With WebGPU the frames show canvases: the HDR is rebuilt from the base and the gain map, and the
// SDR blended from the camera SDR and the effect, on the GPU. Rust sends each image once (preview
// size, full size when zoomed in), so the sliders and the effect hover redraw at once.

const gpu = {
  on: false, key: '', token: 0, info: null,
  base: null, thumb: null, gain: null, baseFull: null, baseFullWant: false,
  tm: new Map(),        // effect at 100 %, preview size: plain method -> texture (or a pending promise)
  tmFull: null, tmFullWant: '',
  k: 100, sdr: { method: null, t: 0 }, shownTm: null,
};
const canvases = { hdr: document.createElement('canvas'), sdr: document.createElement('canvas') };
canvases.hdr.className = canvases.sdr.className = 'gpu';
$('hdr-img').after(canvases.hdr);
$('sdr-img').after(canvases.sdr);

function gpuRelease() {
  for (const t of new Set([gpu.base, gpu.thumb, gpu.gain, gpu.baseFull, gpu.tmFull?.tex])) t?.destroy();
  for (const t of gpu.tm.values()) if (t instanceof GPUTexture) t.destroy();
  Object.assign(gpu, { info: null, base: null, thumb: null, gain: null, baseFull: null, baseFullWant: false, tmFull: null, tmFullWant: '', shownTm: null });
  gpu.tm = new Map();
}

async function gpuOpen(i) {
  const token = ++gpu.token;
  gpuRelease();
  const key = gpu.key = `${S.id}/${i}`;
  const busy = $('sdr-busy');
  busy.textContent = '読み込み中…';
  busy.hidden = false;
  try {
    // all at once: the size and gain parameters, the thumbnail (already made: shown enlarged
    // until the real images come), the camera SDR (the preview stored in the file) and the gain map
    const realP = Promise.all([
      GPUView.texture(`${BASE}preview/${S.id}/${i}`),
      GPUView.texture(`${BASE}gainmap/${S.id}/${i}`),
    ]);
    const thumbP = GPUView.texture(`${BASE}thumb/${S.id}/${i}`).catch(() => null);
    const info = await invoke('gain_info', { index: i });
    if (token !== gpu.token) { realP.then((ts) => ts.forEach((t) => t.destroy())).catch(() => {}); thumbP.then((t) => t?.destroy()); return; }
    gpu.info = info;
    img = { w: info.width, h: info.height };
    applyView();
    thumbP.then((t) => {
      if (!t) return;
      if (token !== gpu.token || gpu.base) { t.destroy(); return; }
      gpu.thumb = gpu.base = t;
      gpuDraw();
    });
    const [base, gain] = await realP.catch((e) => { thumbP.then((t) => { if (t && gpu.thumb !== t) t.destroy(); }); throw e; });
    if (token !== gpu.token) { base.destroy(); gain.destroy(); return; }
    if (gpu.thumb) { gpu.thumb.destroy(); gpu.thumb = null; }
    Object.assign(gpu, { base, gain });
    gpuDraw();
    markReady(key);
    await gpuSdr({ method: gpu.sdr.method, sdr: gpu.sdr.t });
    if (token !== gpu.token) return;
    busy.hidden = true;
    requestHiRes();
    // then every effect, one after another, so hovering the effect row shows them at once
    for (const m of METHOD_ORDER) {
      if (m === 'camera') continue;
      await gpuTm(m, token).catch(() => {});
      if (token !== gpu.token) return;
    }
  } catch (e) {
    if (token === gpu.token) { busy.textContent = `表示できません：${e.message || e}`; }
  }
}

/** The effect at 100 % (preview size) as a texture, loaded once per image. */
function gpuTm(method, token = gpu.token) {
  const m = plain(method);
  const have = gpu.tm.get(m);
  if (have) return Promise.resolve(have);
  const p = GPUView.texture(`${BASE}sdr/${S.id}/${gpu.key.split('/')[1]}/${m}/100`).then((t) => {
    if (token !== gpu.token) { t.destroy(); throw new Error('stale'); }
    gpu.tm.set(m, t);
    return t;
  });
  gpu.tm.set(m, p);
  p.catch(() => { if (gpu.tm.get(m) === p) gpu.tm.delete(m); });
  return p;
}

async function gpuSdr(c) {
  gpu.sdr = { method: c.method ? plain(c.method) : null, t: c.method ? c.sdr : 0 };
  const m = gpu.sdr.method;
  if (m && !(gpu.tm.get(m) instanceof GPUTexture) && gpu.base) {
    const busy = $('sdr-busy');
    busy.textContent = '作成中…';
    busy.hidden = false;
    try { await gpuTm(m); } catch { return; }
    if (gpu.sdr.method === m) busy.hidden = true;
  }
  gpuDraw();
  requestHiRes();
}

// zoomed beyond the preview's own pixels: full-size base and effect (made by Rust on demand)
function gpuHiRes() {
  if (!gpu.base || gpu.thumb || !geo || hovering || geo.w * dpr() <= gpu.base.width * 1.05) return;
  if (cards.left > 0) return;  // after the effect thumbnails (asked again when they are done)
  const token = gpu.token, i = gpu.key.split('/')[1];
  const busy = $('sdr-busy');
  if (!gpu.baseFull && !gpu.baseFullWant) {
    gpu.baseFullWant = true;
    GPUView.texture(`${BASE}base/${S.id}/${i}`).then((t) => {
      if (token !== gpu.token) return t.destroy();
      gpu.baseFull = t;
      gpuDraw();
    }).catch(() => { gpu.baseFullWant = false; });
  }
  const m = gpu.sdr.method;
  if (m && gpu.tmFull?.m !== m && gpu.tmFullWant !== m) {
    gpu.tmFullWant = m;
    busy.textContent = '高解像度を作成中…';
    busy.hidden = false;
    GPUView.texture(`${BASE}sdrfull/${S.id}/${i}/${m}/100`).then((t) => {
      if (token !== gpu.token || gpu.tmFullWant !== m) return t.destroy();
      gpu.tmFull?.tex.destroy();
      gpu.tmFull = { m, tex: t };
      busy.hidden = true;
      gpuDraw();
    }).catch(() => { if (gpu.tmFullWant === m) { gpu.tmFullWant = ''; busy.hidden = true; } });
  }
}

const FLAT = { gain_min: [0, 0, 0], gain_max: [0, 0, 0], gamma: [1, 1, 1], offset_sdr: [0, 0, 0], offset_hdr: [0, 0, 0] };
let drawQueued = false;
function gpuDraw() {
  if (!gpu.on || drawQueued) return;
  drawQueued = true;
  requestAnimationFrame(() => { drawQueued = false; gpuDrawNow(); });
}
function gpuDrawNow() {
  if (!gpu.on || !gpu.base || !gpu.info || !geo) return;
  const r = dpr();
  const full = gpu.baseFull && geo.w * r > gpu.base.width * 1.05;
  const m = gpu.sdr.method;
  let tm = null;
  if (m) {
    tm = full && gpu.tmFull?.m === m ? gpu.tmFull.tex : gpu.tm.get(m);
    tm = tm instanceof GPUTexture ? tm : gpu.shownTm;  // still coming: keep the last one meanwhile
    gpu.shownTm = tm;
  }
  const thumb = !!gpu.thumb && gpu.base === gpu.thumb;  // placeholder: no gain map yet, shown flat
  const common = {
    base: full ? gpu.baseFull : gpu.base, gain: gpu.gain, tm: thumb ? null : tm, info: thumb ? FLAT : gpu.info,
    k: gpu.k / 100, t: gpu.sdr.t / 100,
    cw: Math.round(geo.fw * r), ch: Math.round(geo.fh * r),
    rect: [geo.x * r, geo.y * r, geo.w * r, geo.h * r],
  };
  const at = { overlay: geo.fw * split * r, side: 1e9, hdr: 1e9, sdr: -1 }[mode];
  GPUView.draw(canvases.hdr, { ...common, split: at });
  if (mode === 'side') GPUView.draw(canvases.sdr, { ...common, split: -1 });
}

GPUView.init().then((ok) => {
  if (!ok) return;
  GPUView.attach(canvases.hdr);
  GPUView.attach(canvases.sdr);
  if (S && sel >= 0) renderDetail();
});

// ------------------------------------------------------------------ overlay mode (before / after slider)
// SDR lies on the HDR in the same frame; left of the divider shows HDR, right shows SDR.

// display mode: 'overlay' (default), 'side', 'hdr' (HDR only), 'sdr' (SDR only)
const MODES = ['overlay', 'side', 'hdr', 'sdr'];
let mode = MODES.includes(localStorage.getItem('h2s.compare')) ? localStorage.getItem('h2s.compare') : 'overlay';
let overlay = mode !== 'side';  // one frame (overlay / HDR only / SDR only)
let split = 0.5;   // divider position, fraction of the frame width

const hdrFrame = $('hdr-img').parentElement;
const sdrFrame = $('sdr-img').parentElement;
hdrFrame.insertAdjacentHTML('beforeend',
  '<div id="divider"><div class="grab"></div><div class="knob">⇔</div></div><span class="side-label" id="lbl-hdr">HDR</span><span class="side-label" id="lbl-sdr">SDR</span>'
  + '<span id="d-meta"></span><span id="hdr-env" class="tag warn"></span>');

function setMode(m) {
  mode = m;
  const on = m !== 'side';
  overlay = on;
  localStorage.setItem('h2s.compare', m);
  $('compare').classList.toggle('overlay', on);
  $('compare').dataset.mode = m;
  // the SDR image (and its busy label) move into the HDR frame and back
  const to = on ? hdrFrame : sdrFrame;
  to.appendChild($('sdr-img'));
  to.appendChild($('sdr-busy'));
  to.appendChild($('lbl-sdr'));
  if (m !== 'overlay') $('sdr-img').style.clipPath = '';
  document.querySelectorAll('[data-mode]').forEach((b) => { if (b.tagName === 'BUTTON') b.classList.toggle('on', b.dataset.mode === m); });
  applyView();
  requestAnimationFrame(() => applyView());
}

function placeDivider() {
  gpuDraw();
  if (mode !== 'overlay' || !geo) return;
  const sx = geo.fw * split;
  $('divider').style.left = `${sx}px`;
  // clip-path works in the image's own box: cut off what lies left of the divider
  $('sdr-img').style.clipPath = `inset(0 0 0 ${Math.max(0, sx - geo.x)}px)`;
}

$('divider').addEventListener('pointerdown', (e) => {
  if (e.button !== 0) return;
  e.preventDefault();
  e.stopPropagation();  // no panning
  const d = $('divider');
  d.setPointerCapture(e.pointerId);
  document.body.classList.add('resizing');
  d.onpointermove = (m) => {
    const r = hdrFrame.getBoundingClientRect();
    split = Math.min(1, Math.max(0, (m.clientX - r.left) / r.width));
    placeDivider();
  };
  d.onpointerup = d.onpointercancel = () => {
    d.onpointermove = d.onpointerup = d.onpointercancel = null;
    document.body.classList.remove('resizing');
  };
});
$('divider').addEventListener('dblclick', (e) => { e.stopPropagation(); split = 0.5; placeDivider(); });
document.querySelectorAll('button[data-mode]').forEach((b) => (b.onclick = () => setMode(b.dataset.mode)));
setMode(mode);

$('hdr-img').addEventListener('load', () => {
  const el = $('hdr-img');
  if (el.naturalWidth !== img.w || el.naturalHeight !== img.h) img = { w: el.naturalWidth, h: el.naturalHeight };
  applyView();
});
// the frame changes size with the layout (side by side / stacked / overlay) as well as the window
{
  const ro = new ResizeObserver(() => applyView());
  ro.observe($('compare'));
  ro.observe($('hdr-img').parentElement);
}
$('z-fit').onclick = fitView;
$('z-100').onclick = () => zoomAt(1 / dpr());
$('z-in').onclick = () => zoomStep(Math.SQRT2);
$('z-out').onclick = () => zoomStep(1 / Math.SQRT2);

for (const fr of frames()) {
  const local = (e) => { const r = fr.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top]; };
  // pinch (ctrlKey) or ⌘+scroll zooms; plain scrolling pans when zoomed
  fr.addEventListener('wheel', (e) => {
    if (!geo) return;
    e.preventDefault();
    if (e.ctrlKey || e.metaKey) {
      const [px, py] = local(e);
      zoomAt((geo.w / img.w) * Math.exp(-e.deltaY * (e.ctrlKey ? 0.01 : 0.002)), px, py);
    } else if (!view.fit) {
      view.u += e.deltaX / geo.w;
      view.v += e.deltaY / geo.h;
      applyView();
    }
  }, { passive: false });
  fr.addEventListener('pointerdown', (e) => {
    if (e.button !== 0 || view.fit) return;
    e.preventDefault();
    fr.setPointerCapture(e.pointerId);
    document.body.classList.add('panning');
    let lx = e.clientX, ly = e.clientY;
    fr.onpointermove = (m) => {
      view.u -= (m.clientX - lx) / geo.w;
      view.v -= (m.clientY - ly) / geo.h;
      lx = m.clientX; ly = m.clientY;
      applyView();
    };
    fr.onpointerup = fr.onpointercancel = () => {
      fr.onpointermove = fr.onpointerup = fr.onpointercancel = null;
      document.body.classList.remove('panning');
    };
  });
  fr.addEventListener('dblclick', (e) => {
    if (view.fit) { const [px, py] = local(e); zoomAt(1 / dpr(), px, py); } else fitView();
  });
}

// ↑/↓: the tile in the next row above / below (across groups) nearest to the current column
function verticalNeighbor(dir) {
  if (!isShown(sel)) return sel;
  const cur = tiles[sel].getBoundingClientRect();
  const cx = cur.left + cur.width / 2;
  let best = null;
  for (const i of order) {
    if (!isShown(i)) continue;
    const r = tiles[i].getBoundingClientRect();
    const dy = (r.top - cur.top) * dir;
    if (dy < 4) continue;
    const dx = Math.abs(r.left + r.width / 2 - cx);
    if (!best || dy < best.dy - 4 || (Math.abs(dy - best.dy) <= 4 && dx < best.dx)) best = { i, dy, dx };
  }
  return best ? best.i : sel;
}

document.addEventListener('keydown', (e) => {
  if (!S || !$('modal').hidden || sel < 0) return;
  // undo: ⌘Z (Windows Ctrl+Z); redo: ⇧⌘Z (Windows Ctrl+Y or Ctrl+Shift+Z)
  const mod = isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
  if (isMac && mod && MENU_KEYS.has(e.key.toLowerCase())) return;  // the menu bar does these
  if (!isMac && mod && e.altKey && ['Digit1', 'Digit2'].includes(e.code)) {
    e.preventDefault();
    runMenu(e.code === 'Digit1' ? 'panel-grid' : 'panel-detail');
    return;
  }
  if (mod && !e.altKey && ['z', 'y'].includes(e.key.toLowerCase())) {
    const k = e.key.toLowerCase();
    if (k === 'y' && isMac) return;
    e.preventDefault();
    travel(k === 'z' && !e.shiftKey);
    return;
  }
  const menuKey = { o: 'open', e: 'export', c: 'copy', v: 'paste', 1: 'mode-overlay', 2: 'mode-side', 3: 'mode-hdr', 4: 'mode-sdr' }[e.key.toLowerCase()];
  if (mod && !e.altKey && !e.shiftKey && MENU_ACTIONS[menuKey]) {
    e.preventDefault();  // Windows: the menu bar's keys without a menu bar (also on a focused slider)
    runMenu(menuKey);
    return;
  }
  if (e.target.tagName === 'INPUT' && e.target.type !== 'checkbox') return;
  if (mod && e.key.toLowerCase() === 'a') {
    selectAll();
    e.preventDefault();
    return;
  }
  if (e.key === 'Escape' && keyScope === 'methods') { setKeyScope('grid'); return; }
  if (e.key === 'Escape' && picked.size > 1) { select(sel); return; }
  if (!e.altKey && !e.ctrlKey && detailShown()) {
    const zk = { '0': fitView, '1': () => zoomAt(1 / dpr()), '+': () => zoomStep(Math.SQRT2), '=': () => zoomStep(Math.SQRT2), '-': () => zoomStep(1 / Math.SQRT2) }[e.key];
    if (zk) { zk(); e.preventDefault(); return; }
  }
  if (e.metaKey || e.ctrlKey || e.altKey) return;
  // delete: the selected photos go to the trash (while the keys work on the photos, not on the effects)
  if ((e.key === 'Delete' || e.key === 'Backspace') && keyScope === 'grid') {
    e.preventDefault();
    if (!e.repeat) runMenu('trash');
    return;
  }
  // effect row in use: ← → choose the neighboring effect (in the row's order)
  if (keyScope === 'methods' && !e.shiftKey && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) {
    e.preventDefault();
    const cards = [...$('methods').children];
    const k = cards.findIndex((c) => c.classList.contains('on'));
    const n = cards[Math.max(0, Math.min(cards.length - 1, k + (e.key === 'ArrowRight' ? 1 : -1)))];
    if (n && n !== cards[k]) { n.click(); revealMethod(n); }
    return;
  }
  const pos = order.indexOf(sel);
  let next = sel;
  // ← →: the next shown image (folded groups are skipped)
  const step = (d) => { for (let k = pos + d; k >= 0 && k < order.length; k += d) if (isShown(order[k])) return order[k]; return sel; };
  if (e.key === 'ArrowRight') next = step(1);
  else if (e.key === 'ArrowLeft') next = step(-1);
  else if (e.key === 'ArrowDown') next = verticalNeighbor(1);
  else if (e.key === 'ArrowUp') next = verticalNeighbor(-1);
  else return;
  e.preventDefault();
  if (next !== sel) select(next, e.shiftKey ? 'add' : 'only');
});

listen('file-info', (e) => {
  const { session, index, status } = e.payload;
  if (!S || session !== S.id || S.files[index].status) return;
  applyStatus(index, status);
});

function applyStatus(index, status) {
  S.files[index].status = status;
  updateTile(index);
  updateCounts();
  if (index === sel) { renderDetail(); prepare(); }
}

listen('export-progress', (e) => {
  const p = e.payload;
  if (!exporting) {  // the page was reloaded during an export: show its progress again
    exporting = true;
    $('export-area').hidden = true;
    $('progress-area').hidden = false;
    updateCounts();
  }
  progress(p);
  if (p.exported) {
    const [i, choice] = p.exported;
    S.files[i].exported = { ...choice, method: plain(choice.method) };
    S.files[i].exported_gainmap = reencodes(choice) ? gmId() : null;
    S.files[i].exported_sdr = S.export_sdr;
    updateTile(i);
  }
});

listen('export-done', (e) => exportDone(e.payload));

listen('close-requested', (e) => {
  const [pending, busy] = e.payload;
  const why = busy ? '書き出しの途中です。' : `書き出していない変更が ${pending}枚あります。選んだ設定は保存されているので、次に開いたときに続きから書き出せます。`;
  message('終了しますか？', `<p>${why}</p>`, [['キャンセル', null], ['終了する', () => invoke('quit'), true]]);
});

// ------------------------------------------------------------------ update (ADR 0021)
// A newer version found at start is offered by a button (welcome screen and under the thumbnails),
// never by a dialog in the middle of the work.

let newer = null;       // Versions from Rust, when there is a newer one

async function checkUpdate(auto) {
  let mine = null;
  if (!auto) {
    message('アップデートを確認しています…', '<p>しばらくお待ちください。</p>', [['キャンセル', () => { checking = null; }]]);
    mine = checking = {};
  }
  const shown = () => mine && checking === mine;  // not cancelled, nor replaced by another dialog
  let v;
  try {
    v = await invoke('update_check', { auto });
  } catch (e) {
    console.warn('update check:', e);  // at start: offline etc., try again at the next start
    if (shown()) updateFailed('アップデートを確認できませんでした', e);
    return;
  }
  newer = v.newer ? v : null;
  for (const b of document.querySelectorAll('.update-note')) {
    b.hidden = !newer;
    b.textContent = newer ? `新しいバージョン ${newer.newer} があります…` : '';
    b.onclick = updateDialog;
  }
  if (!shown()) return;
  if (newer) updateDialog();
  else message('最新のバージョンです', `<p>HDR JPEG Tuner ${esc(v.current)} は最新です。</p>`);
}

function updateFailed(title, e) {
  message(title, `<p>${esc(String(e))}</p>`, [['ダウンロードページを開く', openReleasePage], ['OK', null, true]]);
}

function openReleasePage() {
  invoke('update_page').catch((e) => message('ページを開けませんでした', esc(String(e))));
}

function updateDialog() {
  if (updating) return showUpdating();
  if (exporting) return message('更新できません', '<p>書き出しが終わってから更新してください。</p>');
  const how = newer.blocked ? `<p>${esc(newer.blocked)}</p>`
    : `<p>ダウンロードして更新し、アプリを再起動します。${S ? '写真の設定は保存されているので、再起動のあとフォルダを開き直すと続きから作業できます。' : ''}</p>`;
  message('新しいバージョンがあります', `
    <p>HDR JPEG Tuner ${esc(newer.newer)} が公開されています（今のバージョンは ${esc(newer.current)}）。</p>
    ${how}
    <p><button id="up-page">変更点を見る</button></p>`,
  newer.blocked ? [['OK', null, true]] : [['あとで', null], ['更新して再起動', startUpdate, true]]);
  $('up-page').onclick = openReleasePage;
}

async function startUpdate() {
  try {
    await invoke('update_install');  // only starts it; the events below tell how it goes
  } catch (e) {
    updateFailed('更新できませんでした', e);
  }
}

function showUpdating() {
  message('更新しています', '<div class="bar"><div id="up-fill"></div></div><p id="up-text"></p>',
    [['中止', () => invoke('update_cancel')]]);
  renderUpdating();
}
function renderUpdating() {
  if (!$('up-fill')) return;  // another dialog is over it
  const { done, total, installing } = updating;
  const mb = (n) => (n / 1e6).toFixed(1);
  $('up-fill').style.width = `${total ? (100 * done) / total : 0}%`;
  $('up-text').textContent = installing ? 'インストールしています… 終わるとアプリが再起動します。'
    : `ダウンロード中 ${mb(done)}${total ? ` / ${mb(total)}` : ''} MB`;
  $('m-buttons').lastChild.disabled = installing;
}
function updateProgress(p) {
  const first = !updating;
  updating = p;
  if (first) showUpdating();
  else renderUpdating();
}
listen('update-progress', (e) => updateProgress(e.payload));
listen('update-ended', (e) => {
  updating = null;
  if (e.payload) updateFailed('更新できませんでした', e.payload);
  else if ($('up-fill')) { $('modal').hidden = true; $('m-body').innerHTML = ''; }
  updateMenu();
});
// the page may have been reloaded during an update: show its progress again
invoke('update_status').then((p) => { if (p && !updating) updateProgress(p); });
checkUpdate(true);

// after a reload of the page the folder is still open on the Rust side: show it again;
// otherwise open the folder given at launch, if any
invoke('current_session').then((v) => {
  if (v) return show(v);
  return invoke('startup_path').then((p) => (p ? open(p) : null));
}).catch((e) => message('開けませんでした', esc(String(e))));

// drag & drop: a folder (or a photo inside one) opens that folder
listen('tauri://drag-enter', () => { $('drop').hidden = false; });
listen('tauri://drag-leave', () => { $('drop').hidden = true; });
listen('tauri://drag-drop', (e) => {
  $('drop').hidden = true;
  const paths = (e.payload && e.payload.paths) || [];
  if (paths.length) openDropped(paths[0]);
});


// ------------------------------------------------------------------ menu bar (macOS)
// Rust sends our items as `menu` events; the page keeps their enabled state current.

// zoom in / out stay on the plain + and − keys (⌘= is awkward on Japanese keyboards)
const MENU_KEYS = new Set(['z', 'a', 'o', 'e', 'c', 'v', '1', '2', '3', '4', '0', 'backspace']);
const MENU_ACTIONS = {
  update: () => checkUpdate(false),
  open: () => pickAndOpen(),
  export: () => exportDialog(),
  undo: () => travel(true),
  redo: () => travel(false),
  copy: () => copySettings(),
  paste: () => pasteSettings(),
  trash: () => moveToTrash(),
  restore: () => restoreFromTrash(),
  'select-all': () => selectAll(),
  'select-one': () => select(sel),
  reset: () => $('d-reset').click(),
  'panel-grid': () => togglePanel('grid'),
  'panel-detail': () => togglePanel('detail'),
  'mode-overlay': () => setMode('overlay'),
  'mode-side': () => setMode('side'),
  'mode-hdr': () => setMode('hdr'),
  'mode-sdr': () => setMode('sdr'),
  'zoom-fit': () => fitView(),
  'zoom-100': () => zoomAt(1 / dpr()),
  'zoom-in': () => zoomStep(Math.SQRT2),
  'zoom-out': () => zoomStep(1 / Math.SQRT2),
  default: () => showDefault(!holdingDefault),
};
function menuEnabled() {
  const open = !!S && sel >= 0 && $('modal').hidden;
  const ok = open && !!S.files[sel]?.status?.ok;
  const main = open && detailShown();
  const shown = ok && main;
  return {
    update: !exporting && !updating && $('modal').hidden,
    open: !exporting && !updating && $('modal').hidden,
    export: !!S && !exporting && !updating && !autoBusy && $('modal').hidden,
    undo: open && history.done.length > 0,
    redo: open && history.undone.length > 0,
    copy: ok,
    paste: open && !!clip && pasteTargets().length > 0,
    trash: open && trashTargets().length > 0,
    restore: open && restoreTargets().length > 0,
    'select-all': open,
    'select-one': open && picked.size > 1,
    reset: open && !$('d-reset').disabled,
    'panel-grid': open, 'panel-detail': open,
    'mode-overlay': main, 'mode-side': main, 'mode-hdr': main, 'mode-sdr': main,
    'zoom-fit': shown, 'zoom-100': shown, 'zoom-in': shown, 'zoom-out': shown,
    default: shown,
  };
}
function runMenu(id) {
  if (MENU_ACTIONS[id] && menuEnabled()[id]) MENU_ACTIONS[id]();
}
function updateMenu() {
  if (!isMac) return;
  const st = menuEnabled();
  const checked = { default: holdingDefault, 'panel-grid': gridShown(), 'panel-detail': detailShown() };
  const k = JSON.stringify([st, checked]);
  if (k === menuSent) return;
  menuSent = k;
  invoke('menu_state', { states: st, checked }).catch(() => {});
}
listen('menu', (e) => runMenu(e.payload));
// dialogs open and close outside the usual updates
new MutationObserver(updateMenu).observe($('modal'), { attributes: true, attributeFilter: ['hidden'] });
updateMenu();
