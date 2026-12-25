# Bundled fonts

The interface ships its fonts so they work offline (R17.2, R17.3). Nothing here is fetched
from the network; `fonts.css` only references files in this folder.

| Font | npm package | Version | Upstream | License |
|---|---|---|---|---|
| Albert Sans (variable, weight 100–900, upright) | `@fontsource-variable/albert-sans` | 5.3.0 (Google Fonts v4, 2025-09-11) | https://github.com/usted/Albert-Sans via https://github.com/google/fonts | SIL OFL 1.1, `OFL-AlbertSans.txt` |
| Noto Sans SC (variable, weight 100–900; same design as Source Han Sans SC / 思源黑体) | `@fontsource-variable/noto-sans-sc` | 5.3.1 (Google Fonts v41, 2026-10-01) | https://github.com/google/fonts | SIL OFL 1.1, `OFL-NotoSansSC.txt` |

Both packages came from the official npm registry (`npm pack`), packaged by
Fontsource (https://github.com/fontsource/font-files).

What was copied:

- Albert Sans: the `latin` and `latin-ext` upright subsets (2 files). Italic is not used.
- Noto Sans SC: every numbered `unicode-range` slice (`noto-sans-sc-<n>-wght-normal.woff2`,
  97 files, about 4.4 MB in total). The browser downloads only the slices that contain
  characters on screen. Its latin / cyrillic / vietnamese subsets are left out: Latin text
  uses Albert Sans.
- `fonts.css` is generated from the packages' `index.css`: the same `@font-face` blocks and
  `unicode-range` values, with the family names changed from "Albert Sans Variable" /
  "Noto Sans SC Variable" to "Albert Sans" / "Noto Sans SC" and the urls pointed at this folder.

Font stack (style.css): `"Albert Sans", "Noto Sans SC", system-ui, sans-serif`.

To update: `npm pack` both packages outside the project, extract them, and regenerate
`fonts.css` and the woff2 files the same way (keep this table in step).
