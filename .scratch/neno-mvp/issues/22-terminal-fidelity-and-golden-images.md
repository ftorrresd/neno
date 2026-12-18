# 22: Terminal fidelity and golden images

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Everything programs draw renders correctly, and the frame-rendering test seam exists: frames rendered from a given UI and terminal state are compared with golden images, with no display server.

**Blocked by:** 21 (A window shows a live Session)

**Status:** resolved

- [x] A golden-image harness renders frames from UI state and terminal state and compares them with stored images, without a display server.
- [x] True colour, all ANSI styles, every underline style, reverse video and every cursor shape render correctly.
- [x] Wide, combining and ambiguous-width characters, box drawing, Nerd Font glyphs and Powerline separators render correctly, with the grid following terminal cell-width rules.
- [x] HiDPI and fractional scale factors give sharp text and an aligned grid.
- [x] Font family and size are settings. User fonts are found without the fontconfig library.

## Comments

- G01 (branch `ticket/G01`) built the golden-image harness (`neno_render::golden`, PNGs in `crates/neno-render/tests/golden/`, `cargo xtask golden --update`, `.actual.png`/`.diff.png` written on a mismatch) and golden scenes from a local terminal fed bytes: all ANSI styles, every underline style (with colours), 16/256/true colour, reverse video, every cursor shape (block, bar, underline, hollow when unfocused, block on a wide character), wide/combining/ambiguous characters, box drawing, blocks and braille (drawn from geometry so lines join), Nerd Font icons and Powerline separators, scales 1.25/1.5/2 and an 18 pt font. Tests also check that box lines join across cells in solid colour at scales 1–3, that a font family and size are settings, that fonts in a user directory and installed fonts are found with libfontconfig/libfreetype never loaded, and fallback to an installed font. Not verified here: CJK and colour emoji glyphs (no such fonts on this machine; the embedded font has neither, and swash can't draw COLRv1 emoji), and Wayland fractional scaling (WSLg has no fractional-scale protocol; X11 scale factors 1.25/1.5/2 were tried). API: the shared notes `gui-core.md`.
- M22 (branch `ticket/M22`): font family and size are config settings, `[font] family` and `size` (points, 4 to 144), checked with line numbers and in the JSON Schema; `neno config check` warns about a family that isn't installed, and `neno config fonts` lists the families neno finds (fonts.conf folders, including `~/.local/share/fonts`, read without the fontconfig library). Windows draw with them (`Look::from_config`); a missing family falls back to the embedded font at the configured size. The configuration skill has a Font section. Tests: `config_font.rs`, `config_schema.rs`, `config_cli.rs` (a font installed only in the sandbox's `~/.local/share/fonts` is found), `connection.rs` (the Session takes the grid of the configured size; `Connection::set_font` refits the window and its Sessions), `fonts.rs` (fallback settings; a wide character from an installed font spans both cells). I reviewed the golden PNGs and ran `cargo xtask golden`, and checked on WSLg (Wayland) that the real `neno --connect` takes `[font]` from the config file.
- Deviation: a saved font change applies to windows opened afterwards. Nothing in the app reloads the config file yet. Whoever wires `LiveConfig` into the app (P01, themes 01) should call `Connection::set_font` on `Reload::Applied`.
- Not done: cursor blinking and SGR 5 text blink. Both are drawn steady, because blinking needs a timer and an idle window must not wake. The spec doesn't ask for blinking.
- Not verified here (same as G01): CJK and colour emoji glyphs, because this machine has no CJK or emoji font. Wide-character fallback is verified with DejaVu Sans ☕. Wayland fractional scaling is also unverified, because WSLg has no fractional-scale protocol; X11 and golden scales 1.25, 1.5 and 2 pass.
- Resolved: merged into integration/all-specs in d9a520e (branch ticket/M22); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
