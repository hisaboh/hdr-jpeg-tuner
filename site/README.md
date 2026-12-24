# Landing site

Static pages with no build step: the front page (`index.html`, `page.js`) and the guide (`guide.html`, `guide.css`). Both use `style.css`, with the language switch and the before/after divider in `shared/`.

Preview: `python3 -m http.server 8000 --directory site`, then open <http://localhost:8000>.

- **Languages**: English is in the HTML and is the default. Japanese is in `data-ja` (text) and `data-ja-<attribute>` next to it. `?lang=ja` opens the page in Japanese, and the visitor's choice is remembered.
- **Images**: made from `samples/` with `h2s render`. `assets/hdr/` holds real Ultra HDR JPEGs, so do not re-compress those (it removes the gain map). `assets/lily-gainmap.webp` uses the same INFERNO colors as `proto/compare.py`.
- **Guide**: update it together with "How to use" in the READMEs.
- **Fonts**: loaded from Google Fonts.

`archive/` keeps two earlier patterns, `a/` (Viewing booth) and `c/` (Brighter than white). They share the assets above and are marked `noindex`.

Merging a change of `site/` to main publishes it to <https://hisaboh.github.io/hdr-jpeg-tuner/> (`.github/workflows/pages.yml`).
