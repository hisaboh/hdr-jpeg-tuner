// Tell visitors what their own screen is showing, and offer the HDR/SDR switch only where it works.
(() => {
  const NOTES = {
    en: {
      sdr: 'This screen is showing SDR, so the two look different: you are seeing the SDR inside each file.',
      hdr: 'This screen can show HDR. Switch between the two views and watch the photos match, then differ.',
      nolimit: 'This screen can show HDR. If your browser shows HDR photos, the two look the same.',
    },
    ja: {
      sdr: 'この画面はSDRで表示しています。それぞれのファイルの中のSDRが見えているので、2枚は違って見えます。',
      hdr: 'この画面はHDRを表示できます。表示を切り替えると、2枚がそろったり、違って見えたりします。',
      nolimit: 'この画面はHDRを表示できます。ブラウザがHDR写真に対応していれば、2枚は同じに見えます。',
    },
  };
  const screen = matchMedia('(dynamic-range: high)');
  const canLimit = CSS.supports('dynamic-range-limit', 'standard');
  const section = document.querySelector('.proof');
  const sw = document.getElementById('range-switch');
  const note = document.getElementById('screen-note');

  function update() {
    const state = !screen.matches ? 'sdr' : canLimit ? 'hdr' : 'nolimit';
    sw.hidden = state !== 'hdr';
    note.textContent = NOTES[document.documentElement.lang === 'ja' ? 'ja' : 'en'][state];
  }
  sw.addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    section.dataset.range = b.dataset.show;
    for (const x of sw.children) x.setAttribute('aria-pressed', String(x === b));
  });
  screen.addEventListener('change', update);
  document.addEventListener('langchange', update);
})();
