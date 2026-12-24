// HDR strength of the lily: real files exported at 50, 100 and 125%, and the matching bar on the scale.
(() => {
  const STOPS = { 50: '1.3', 100: '2.6', 125: '3.2' };
  const NOTES = {
    en: {
      sdr: 'This screen is showing SDR, so the photo looks the same at every strength. On HDR screens, the petals change in brightness.',
      hdr: 'This screen can show HDR. If your browser shows HDR photos, the petals change in brightness. How bright they get depends on your screen.',
    },
    ja: {
      sdr: 'この画面はSDRで表示しているので、どの強さでも同じに見えます。HDR対応の画面では、花びらの明るさが変わります。',
      hdr: 'この画面はHDRを表示できます。ブラウザがHDR写真に対応していれば、花びらの明るさが変わります。どこまで明るくなるかは画面によります。',
    },
  };
  const SUM = {
    en: { sdr: 'This screen is showing SDR, so the SDR photo and the HDR photo look the same here.', hdr: 'This screen can show HDR. If your browser shows HDR photos, the HDR photo looks brighter than the SDR photo.' },
    ja: { sdr: 'この画面はSDRで表示しているので、SDR写真とHDR写真は同じに見えます。', hdr: 'この画面はHDRを表示できます。ブラウザがHDR写真に対応していれば、HDR写真のほうが明るく見えます。' },
  };
  const screen = matchMedia('(dynamic-range: high)');
  const note = document.getElementById('screen-note');
  const stops = document.getElementById('lily-stops');
  let strength = '100';
  const update = () => {
    const lang = document.documentElement.lang === 'ja' ? 'ja' : 'en';
    const state = screen.matches ? 'hdr' : 'sdr';
    note.textContent = NOTES[lang][state];
    document.getElementById('sum-note').textContent = SUM[lang][state];
    stops.textContent = lang === 'ja' ? `${STOPS[strength]}段` : `${STOPS[strength]} stops`;
  };
  document.querySelector('fieldset').addEventListener('change', (e) => {
    const k = strength = e.target.value;
    document.getElementById('lily-2').src = `../assets/hdr/lily-${k}.jpg`;
    document.getElementById('lily-row').style.setProperty('--s', STOPS[k]);
    update();
  });
  screen.addEventListener('change', update);
  document.addEventListener('langchange', update);
})();
