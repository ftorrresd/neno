# 21: A window shows a live Session

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** `neno --connect <host>` opens a window showing a new live Session on that Host, with typing and resizing working. This is the GUI tracer bullet: platform layer, CPU renderer, fonts and keyboard input, end to end (ADR 0014).

**Blocked by:** 15 (Attach to a Session through the bridge (headless)), 19 (Config file and Workspace state)

**Status:** ready-for-agent

- [ ] All winit code (0.31, pinned to an exact beta) sits behind a thin platform module.
- [ ] Frames are drawn on the CPU through softbuffer, with text from cosmic-text and swash, an embedded monospaced Nerd Font (licence audited) and a glyph cache.
- [ ] Keystrokes are encoded with libghostty-vt's key encoder and sent to the Session. Resizing the window resizes the Session.
- [ ] Only changed rows are redrawn, frames are capped at the display refresh rate, hidden windows aren't drawn, and nothing redraws while idle.
- [ ] `neno --connect <host>` opens a window attached to a new Session, using key or agent login.
- [ ] It runs under both X11 and Wayland.
