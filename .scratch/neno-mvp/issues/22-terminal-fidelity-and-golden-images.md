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
