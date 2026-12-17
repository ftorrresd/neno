# JetBrains Mono Nerd Font Mono: licence audit

The Client embeds four faces of **JetBrainsMono Nerd Font Mono** from the
official Nerd Fonts release **v3.5.1** (asset `JetBrainsMono.tar.xz`,
SHA-256 `04d5e8f903693f9dd13e16f867e994834e681eb3c72c0d337a770dcda09010cf`,
the digest GitHub publishes for the asset). They are stored unmodified in
`crates/neno-render/fonts/`:

| File | SHA-256 |
| --- | --- |
| `JetBrainsMonoNerdFontMono-Regular.ttf` | `f2a5ea6cfab397445ffab00c0370927b66d61e560a05db5db271b42006381c1a` |
| `JetBrainsMonoNerdFontMono-Bold.ttf` | `bfcf9a917276ffc058867d87cbc8a5b2f1ab0f4b710e9170dc02763ccb80bd4b` |
| `JetBrainsMonoNerdFontMono-Italic.ttf` | `31efd6ead98746f5b0afa1ee6dba60267ad48db36428360bee327bec10621f97` |
| `JetBrainsMonoNerdFontMono-BoldItalic.ttf` | `9dba502e00e35209f6ed2a151c7376c051657b067cdebbc6e52d06cb9002cf31` |

## What is in the font, and under which licence

- **JetBrains Mono 2.304** (the base font): SIL Open Font License 1.1 with
  no Reserved Font Name (SPDX `OFL-1.1-no-RFN`), copyright 2020 The
  JetBrains Mono Project Authors. `OFL.txt` (shipped in the release
  archive, identical to the copy in the Nerd Fonts repository) and
  `AUTHORS.txt`.
- **The patched font as a whole** is OFL-1.1 (Nerd Fonts' `LICENSE`, copied
  here as `NERD-FONTS-LICENSE`, which also covers the patcher's MIT code).
- **Icon glyph sets merged in by the patcher** (Nerd Fonts'
  `license-audit.md` and `src/glyphs/README.md`, both copied here, list
  them; the licence files are in `glyphs/`):

  | Glyph set | Licence | File |
  | --- | --- | --- |
  | Codicons 0.0.45 | CC BY 4.0 | `glyphs/codicons-LICENSE.txt` |
  | Devicons 2.17.0 | MIT | (upstream ships none in Nerd Fonts; MIT per the audit) |
  | Font Awesome 6.5.1 (icons) | CC BY 4.0 | `glyphs/font-awesome-LICENSE.txt` |
  | Font Awesome Extension 0.0.3 | MIT | (per the audit) |
  | Font Logos 1.3.0 | Unlicense | (per the audit) |
  | Material Design Icons | Apache-2.0 / Pictogrammers Free License | `glyphs/materialdesign-LICENSE` |
  | Octicons 18.3.0 | MIT | `glyphs/octicons-LICENSE` |
  | Seti-UI and original Nerd Fonts glyphs | MIT | `NERD-FONTS-LICENSE` |
  | Pomicons 1.001 | OFL-1.1 (RFN "Pomicons") | `glyphs/pomicons-LICENSE` |
  | Powerline Extra Symbols 1.200 | MIT | `glyphs/powerline-extra-LICENSE` |
  | Powerline Symbols | MIT | `glyphs/powerline-symbols-LICENSE.txt` |
  | IEC Power Symbols | MIT | (per the audit) |
  | Weather Icons 2.0.10 | OFL-1.1 | `glyphs/weather-icons-OFL.txt` |
  | extraglyphs (from Hack) | MIT | (per the audit) |

## Verdict

Embedding is allowed. OFL-1.1 permits bundling and embedding a font in
software, sold or not, as long as the font isn't sold on its own and its
copyright notice and licence travel with every copy; this directory is that
notice. The font is used unmodified, so no renaming applies (JetBrains Mono
has no Reserved Font Name; Pomicons' RFN only restricts modified versions).
The CC BY 4.0 icon sets (Codicons, Font Awesome) need attribution, given by
this directory in the release notices. The MIT, Apache-2.0 and Unlicense
glyph sets need only their notices. None of the licences is copyleft for
the software that embeds the font, so neno stays MIT OR Apache-2.0
(ADR 0007).

Updating the font: take a new Nerd Fonts release asset, check its digest,
replace the four files and the table above, and re-read `license-audit.md`
for new glyph sets.
