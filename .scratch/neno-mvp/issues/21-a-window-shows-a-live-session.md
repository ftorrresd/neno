# 21: A window shows a live Session

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** `neno --connect <host>` opens a window showing a new live Session on that Host, with typing and resizing working. This is the GUI tracer bullet: platform layer, CPU renderer, fonts and keyboard input, end to end (ADR 0014).

**Blocked by:** 15 (Attach to a Session through the bridge (headless)), 19 (Config file and Workspace state)

**Status:** resolved

- [x] All winit code (0.31, pinned to an exact beta) sits behind a thin platform module.
- [x] Frames are drawn on the CPU through softbuffer, with text from cosmic-text and swash, an embedded monospaced Nerd Font (licence audited) and a glyph cache.
- [x] Keystrokes are encoded with libghostty-vt's key encoder and sent to the Session. Resizing the window resizes the Session.
- [x] Only changed rows are redrawn, frames are capped at the display refresh rate, hidden windows aren't drawn, and nothing redraws while idle.
- [x] `neno --connect <host>` opens a window attached to a new Session, using key or agent login.
- [x] It runs under both X11 and Wayland.

## Comments

- G01 (branch `ticket/G01`) built everything here that doesn't need a Host. `crates/neno-platform` is the thin winit `=0.31.0-beta.5` + softbuffer layer: `run(App)` with resize, scale, redraw, key, IME, focus, occlusion and close events; `Window::present` copies only damaged rows; `Keyboard` turns winit keys into libghostty-vt key events (tested end to end through the encoder: text, Ctrl/Alt, cursor and function keys, DECCKM, kitty, numpad, left/right modifiers); `FramePacer` caps frames at the monitor refresh on X11 (the compositor paces Wayland) and draws nothing while hidden or idle (0 CPU ticks over 5 s idle). `crates/neno-render` draws frames on the CPU with cosmic-text and swash, the embedded JetBrainsMono Nerd Font Mono (audit in `licenses/jetbrains-mono-nerd-font/`) and a glyph cache, redrawing only changed rows. neno-vt gained the render state, key encoder, `Terminal::resize_with_cell_size` and `set_default_colors`. The developer example `cargo run --release -p neno-platform --example local-shell` runs a local shell in a window; tried under WSLg Wayland, XWayland and Xvfb (typed keys via XTEST), first frame in 8–30 ms, 16 MB RSS, and `NENO_DISPLAY_TESTS=1 cargo test -p neno-platform --test display` passes on both backends. Still for this ticket: `neno --connect <host>` wiring the Session (output into the terminal, encoded keys and resizes to the Session), terminal replies to queries, and checks on real GNOME/KDE. API and wiring steps: the shared notes `gui-core.md`.

## Comments

- M21 (branch `ticket/M21`): `neno --connect <host>` runs the desktop app in `crates/neno/src/app/` (`neno::app`; structure in the shared notes `gui-app.md`), which opens Hosts through ticket 17's `releases::HostSessions`. Tests: `crates/neno/tests/connection.rs` (Seam 2: a window drawn into a headless surface against locally started bridges: typing, Ctrl+C, the Session takes the window's size and follows resizes, damage covers every changed pixel, nothing drawn while idle, close detaches, an Ended Session closes the window, the window's Theme colours the replica, failures shown), `tests/connect_cli.rs`, and `tests/display.rs` (container Host over SSH on the real display: key-file login in-process, ssh-agent login with the real binary). Passed on WSLg under Wayland and X11 (XWayland, also at `WINIT_X11_SCALE_FACTOR=1.5`); release build: first frame 151 ms, 0 redraws and 0 CPU ticks over 5 s idle, RSS 53 MB.
- Unverified: real GNOME/KDE desktops (WSLg only); keys typed on a real keyboard into this window (the display test sends key events through the app's key path; the platform's translation of winit keys was checked under Xvfb by G01, and WSLg can't inject keys on Wayland); the refresh-rate cap and hidden-window behaviour come from G01's frame pacer and were not re-measured here.
- Deviations: no host-key, passphrase or password dialogs yet (ticket 27): a Host whose key isn't in a known_hosts file is refused with advice to accept it with `ssh <host>` once. A dropped link shows a notice instead of reconnecting (ticket 16). An Update to ask about is only a line on stderr (ticket 30). The window uses winit's plain decorations until ticket 25's title bar. The cursor doesn't blink. A dev build without an embedded `neno-server` uses `NENO_SERVER_BIN`.
- Resolved: merged into integration/all-specs in c82bed9 (branch ticket/M21); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
- Validation (564e0fc): `neno-platform --test dependencies::winit_is_neno_platforms_alone_pinned_and_without_adwaita` (fe9c3b3) and `renderer::tests::text_drawn_again_comes_from_the_glyph_cache` (b1c196a).
- Walkthrough (89ff9bc, ade247e): the whole frame is presented after an X11 Expose, a resize, a scale or focus change; display test `x11_expose`.
- Validation fixes (50728dc, 2376dfe): `cargo xtask ci display` also runs `neno --test display`, which no CI job ran before.
