# 23: Full keyboard: Kitty protocol, mouse, IME and compose

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Editors and TUIs get precise input, and people who type through an input method or compose keys can type their language.

**Blocked by:** 21 (A window shows a live Session)

**Status:** resolved

- [x] The Kitty keyboard protocol works, with physical keys and left/right modifiers.
- [x] Application cursor and keypad modes work.
- [x] Mouse tracking modes work.
- [ ] IME, compose and dead keys work on X11 and Wayland.
- [x] Keys bound to neno commands never reach the terminal, and all other keys always do.

## Comments

- M23 (branch `ticket/M23`): Kitty, cursor/keypad, mouse (modes 9/1000/1002/1003, X10/UTF-8/SGR/URxvt/SGR-pixels, Shift bypass unless XTSHIFTESCAPE), wheel (wheel buttons, alternate-scroll arrows, scrollback), focus reports (1004) and IME commit/preedit are tested at Seam 2 (`crates/neno/tests/input.rs`, a raw `cat -v` in a Session); real X11 key and pointer events through a private Xvfb + XTEST in `cargo test -p neno-platform --test x11_input` (NENO_DISPLAY_TESTS=1). Notes: `input.md`.
- Not verified: IME, compose and dead keys on Wayland (WSLg's Weston has text-input v1 only, which winit doesn't speak, and no key injection); the keyboard code is shared with X11 and winit composes with libxkbcommon on both.
- Not verified: a real input method daemon (ibus, fcitx: CJK preedit, candidate windows) on either display server; on X11 only XIM's built-in compose was exercised. Composing text is drawn at the cursor (renderer tests) and never sent; committed text is sent.
- Deviation: keys bound to commands are routed by command-palette ticket 01 (`KeyRouter`), not here; with both merged, a Kitty program receives nothing for a bound key's press, repeat and release and `CSI 120;6u` for an unbound Ctrl+Shift+X (`crates/neno/tests/input.rs`).
- Selection (ticket 24) and mouse reports share the pointer: the program has it while it tracks the mouse and Shift isn't held (or it asked for Shift with XTSHIFTESCAPE); a selection drag already under way keeps its motion and release. `Event::Pointer` carries the wheel's own `scroll` delta (lines or pixels, both axes).
- Added beyond the list: the wheel scrolls the scrollback when the program doesn't track the mouse (no other ticket had it), typing returns to the live screen.
- Resolved: merged into integration/all-specs in 3d3742e (branch ticket/M23); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
- Manual by design: real input methods on X11 and Wayland are release checklist items K3 and K4 (`docs/release-checklist.md`); the box stays unticked.
