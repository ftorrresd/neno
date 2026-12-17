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

## Comments

- G01 (branch `ticket/G01`) built everything here that doesn't need a Host. `crates/neno-platform` is the thin winit `=0.31.0-beta.5` + softbuffer layer: `run(App)` with resize, scale, redraw, key, IME, focus, occlusion and close events; `Window::present` copies only damaged rows; `Keyboard` turns winit keys into libghostty-vt key events (tested end to end through the encoder: text, Ctrl/Alt, cursor and function keys, DECCKM, kitty, numpad, left/right modifiers); `FramePacer` caps frames at the monitor refresh on X11 (the compositor paces Wayland) and draws nothing while hidden or idle (0 CPU ticks over 5 s idle). `crates/neno-render` draws frames on the CPU with cosmic-text and swash, the embedded JetBrainsMono Nerd Font Mono (audit in `licenses/jetbrains-mono-nerd-font/`) and a glyph cache, redrawing only changed rows. neno-vt gained the render state, key encoder, `Terminal::resize_with_cell_size` and `set_default_colors`. The developer example `cargo run --release -p neno-platform --example local-shell` runs a local shell in a window; tried under WSLg Wayland, XWayland and Xvfb (typed keys via XTEST), first frame in 8–30 ms, 16 MB RSS, and `NENO_DISPLAY_TESTS=1 cargo test -p neno-platform --test display` passes on both backends. Still for this ticket: `neno --connect <host>` wiring the Session (output into the terminal, encoded keys and resizes to the Session), terminal replies to queries, and checks on real GNOME/KDE. API and wiring steps: the shared notes `gui-core.md`.
