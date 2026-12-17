# 23: Full keyboard: Kitty protocol, mouse, IME and compose

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Editors and TUIs get precise input, and people who type through an input method or compose keys can type their language.

**Blocked by:** 21 (A window shows a live Session)

**Status:** ready-for-agent

- [ ] The Kitty keyboard protocol works, with physical keys and left/right modifiers.
- [ ] Application cursor and keypad modes work.
- [ ] Mouse tracking modes work.
- [ ] IME, compose and dead keys work on X11 and Wayland.
- [ ] Keys bound to neno commands never reach the terminal, and all other keys always do.
