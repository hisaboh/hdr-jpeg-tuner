// The contact sheet: every frame is the same photo rendered by h2s with a different effect.
(() => {
  const EFFECTS = [
    ['original', 'Original', 'the camera’s SDR', 'カメラのSDR'],
    ['mertens', 'Mertens', 'natural', '自然'],
    ['bt2390', 'BT.2390', 'subtle', '控えめ'],
    ['guided', 'Guided', 'strong', '強め'],
    ['hable', 'Hable', 'filmic', 'フィルム調'],
    ['reinhard', 'Reinhard', 'soft', 'やわらか'],
    ['aces', 'ACES', 'filmic, rich', '映画調・濃い'],
    ['agx', 'AgX', 'natural roll-off to white', '白へ自然に'],
    ['drago', 'Drago', 'flat, bright', '平坦・明るい'],
    ['llf', 'Laplacian', 'local contrast', '局所コントラスト'],
    ['gainmask', 'Gain Mask', 'highlights only', '明部だけ強調'],
    ['fp_shadow', 'fp Style', 'tighter shadows', '暗部を締める'],
    ['clear', 'Clear', 'crisper, same colors', '色はそのまま、抜けを良く'],
  ];
  const START = { 279: 'llf', 311: 'llf', 319: 'aces' };
  const sheet = document.getElementById('sheet');
  const big = document.getElementById('big');
  const camera = document.getElementById('big-camera');
  const caption = document.getElementById('caption');
  const hold = document.getElementById('hold');
  const narrow = matchMedia('(max-width: 560px)');
  const picked = { ...START };
  let photo = '279';
  let showingCamera = false;

  const frames = EFFECTS.map(([id, name]) => {
    const b = document.createElement('button');
    b.className = 'frame';
    b.dataset.fx = id;
    b.innerHTML = `<img alt="" width="300" height="200"><span>${name}</span>
      <svg viewBox="0 0 120 90" preserveAspectRatio="none" aria-hidden="true"><path pathLength="1" d="M70 6C38 1 8 14 6 42c-2 30 30 42 60 40 32-2 50-18 48-42C112 16 84 5 50 9"/></svg>`;
    b.addEventListener('click', () => { picked[photo] = id; draw(); });
    return b;
  });

  // rows of film: 4 frames each, 3 on narrow screens
  function layout() {
    const n = narrow.matches ? 3 : 4;
    sheet.replaceChildren();
    for (let i = 0; i < frames.length; i += n) {
      const film = document.createElement('div');
      film.className = 'film';
      film.append(...frames.slice(i, i + n));
      sheet.append(film);
    }
  }

  function draw() {
    const ja = document.documentElement.lang === 'ja';
    const [id, name, en, jp] = EFFECTS.find((e) => e[0] === (showingCamera ? 'original' : picked[photo]));
    const text = ja ? `${name}（${jp}）` : `${name}: ${en}`;
    caption.textContent = text;
    big.src = `../assets/fx/${photo}-${picked[photo]}.webp`;
    big.alt = text;
    camera.src = `../assets/fx/${photo}-original.webp`;
    camera.hidden = !showingCamera;
    hold.classList.toggle('on', showingCamera);
    for (const f of frames) {
      f.setAttribute('aria-pressed', String(f.dataset.fx === picked[photo]));
      f.querySelector('img').src = `../assets/thumb/${photo}-${f.dataset.fx}.webp`;
    }
  }
  const peek = (on) => { if (showingCamera !== on) { showingCamera = on; draw(); } };

  document.querySelector('.photos').addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    photo = b.dataset.photo;
    for (const x of b.parentElement.children) x.setAttribute('aria-pressed', String(x === b));
    draw();
  });

  hold.addEventListener('pointerdown', (e) => { hold.setPointerCapture(e.pointerId); peek(true); });
  for (const t of ['pointerup', 'pointercancel', 'lostpointercapture', 'blur']) hold.addEventListener(t, () => peek(false));
  hold.addEventListener('contextmenu', (e) => e.preventDefault());
  hold.addEventListener('keydown', (e) => { if (e.key === ' ' || e.key === 'Enter') { e.preventDefault(); peek(true); } });
  hold.addEventListener('keyup', () => peek(false));
  // the same key as in the app
  addEventListener('keydown', (e) => { if (e.key.toLowerCase() === 'd' && !e.metaKey && !e.ctrlKey && !e.altKey) peek(true); });
  addEventListener('keyup', (e) => { if (e.key.toLowerCase() === 'd') peek(false); });
  addEventListener('blur', () => peek(false));

  narrow.addEventListener('change', layout);
  document.addEventListener('langchange', draw);
  layout();
})();
