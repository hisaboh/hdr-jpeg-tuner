// Shared by every pattern: the language switch and the before/after divider.
(() => {
  // --- language: English is in the HTML; Japanese is in data-ja* attributes ---
  const ATTRS = ['alt', 'aria-label', 'content', 'aria-valuetext'];
  const nodes = [...document.querySelectorAll('[data-ja]')].map((el) => ({ el, en: el.innerHTML, ja: el.dataset.ja }));
  const attrs = ATTRS.flatMap((name) =>
    [...document.querySelectorAll(`[data-ja-${name}]`)].map((el) => ({
      el, name, en: el.getAttribute(name), ja: el.getAttribute(`data-ja-${name}`),
    })));
  const KEY = 'hdr-jpeg-tuner-site-lang';
  const valid = (l) => (l === 'ja' || l === 'en' ? l : null);
  const stored = () => { try { return valid(localStorage.getItem(KEY)); } catch { return null; } };

  function apply(lang) {
    document.documentElement.lang = lang;
    for (const n of nodes) n.el.innerHTML = n[lang];
    for (const a of attrs) a.el.setAttribute(a.name, a[lang]);
    document.querySelectorAll('[data-lang-switch] [data-set-lang]').forEach((b) =>
      b.setAttribute('aria-pressed', String(b.dataset.setLang === lang)));
    // links to our own pages keep the language, also where nothing can be stored
    document.querySelectorAll('a[data-keep-lang]').forEach((l) => {
      l.search = lang === 'ja' ? '?lang=ja' : '';
    });
    document.dispatchEvent(new CustomEvent('langchange', { detail: lang }));
  }

  document.addEventListener('click', (e) => {
    const b = e.target.closest('[data-set-lang]');
    if (!b) return;
    const lang = b.dataset.setLang;
    try { localStorage.setItem(KEY, lang); } catch { /* private mode: the switch still works for this page */ }
    const url = new URL(location.href);
    if (lang === 'ja') url.searchParams.set('lang', 'ja'); else url.searchParams.delete('lang');
    try { history.replaceState(null, '', url); } catch { /* file:// */ }
    apply(lang);
  });

  // --- before/after divider: an invisible range input over two stacked images ---
  document.querySelectorAll('.cmp').forEach((cmp) => {
    const range = cmp.querySelector('input[type=range]');
    const set = () => cmp.style.setProperty('--p', `${range.value}%`);
    range.addEventListener('input', set);
    set();
  });

  // Page scripts run after this file (both are deferred), so wait for them before the first pass.
  document.addEventListener('DOMContentLoaded', () =>
    apply(valid(new URLSearchParams(location.search).get('lang')) || stored() || 'en'));
})();
