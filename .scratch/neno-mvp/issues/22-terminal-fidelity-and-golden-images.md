# 22: Terminal fidelity and golden images

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Everything programs draw renders correctly, and the frame-rendering test seam exists: frames rendered from a given UI and terminal state are compared with golden images, with no display server.

**Blocked by:** 21 (A window shows a live Session)

**Status:** ready-for-agent

- [ ] A golden-image harness renders frames from UI state and terminal state and compares them with stored images, without a display server.
- [ ] True colour, all ANSI styles, every underline style, reverse video and every cursor shape render correctly.
- [ ] Wide, combining and ambiguous-width characters, box drawing, Nerd Font glyphs and Powerline separators render correctly, with the grid following terminal cell-width rules.
- [ ] HiDPI and fractional scale factors give sharp text and an aligned grid.
- [ ] Font family and size are settings. User fonts are found without the fontconfig library.

## Comments

- G01 (branch `ticket/G01`) built the golden-image harness (`neno_render::golden`, PNGs in `crates/neno-render/tests/golden/`, `cargo xtask golden --update`, `.actual.png`/`.diff.png` written on a mismatch) and golden scenes from a local terminal fed bytes: all ANSI styles, every underline style (with colours), 16/256/true colour, reverse video, every cursor shape (block, bar, underline, hollow when unfocused, block on a wide character), wide/combining/ambiguous characters, box drawing, blocks and braille (drawn from geometry so lines join), Nerd Font icons and Powerline separators, scales 1.25/1.5/2 and an 18 pt font. Tests also check that box lines join across cells in solid colour at scales 1–3, that a font family and size are settings, that fonts in a user directory and installed fonts are found with libfontconfig/libfreetype never loaded, and fallback to an installed font. Not verified here: CJK and colour emoji glyphs (no such fonts on this machine; the embedded font has neither, and swash can't draw COLRv1 emoji), and Wayland fractional scaling (WSLg has no fractional-scale protocol; X11 scale factors 1.25/1.5/2 were tried). API: the shared notes `gui-core.md`.
