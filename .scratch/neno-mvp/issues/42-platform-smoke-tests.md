# 42: Platform smoke tests

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The thin platform layer gets automated smoke tests on real display servers, plus a manual checklist for the desktops neno promises to support.

**Blocked by:** 23 (Full keyboard: Kitty protocol, mouse, IME and compose), 24 (Selection and the text clipboard), 34 (Pasting a screenshot as a Drop)

**Status:** ready-for-agent

- [ ] Automated smoke tests under headless Weston and Xvfb cover text and image clipboard, file drops, keyboard layouts, compose and IME.
- [ ] A manual release checklist covers AlmaLinux 9 GNOME on Wayland, GNOME on X11, and KDE.
- [ ] Each release records the checklist's results.
