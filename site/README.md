# Landing site

Static pages with no build step. Three patterns to choose from; `index.html` shows them side by side.

| Pattern | Idea |
|---|---|
| `a/` Viewing booth | Before and after on neutral grey, plus two real Ultra HDR JPEGs that match in HDR and differ in SDR |
| `c/` Brighter than white | Explains HDR headroom, on a page that steps from black to white |
| `d/` Two photos in one | A and C combined: what is inside the file, then tuning the SDR, then the HDR |

Preview: `python3 -m http.server 8000 --directory site`, then open <http://localhost:8000>.

- **Languages**: English is in the HTML and is the default. Japanese is in `data-ja` (text) and `data-ja-<attribute>` next to it. `?lang=ja` opens a page in Japanese, and the visitor's choice is remembered.
- **Images**: made from `samples/` with `h2s render`; `assets/hdr/` holds real Ultra HDR JPEGs, so do not re-compress those (it removes the gain map).
- **Fonts**: loaded from Google Fonts.
