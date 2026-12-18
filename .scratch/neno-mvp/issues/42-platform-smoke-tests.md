# 42: Platform smoke tests

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The thin platform layer gets automated smoke tests on real display servers, plus a manual checklist for the desktops neno promises to support.

**Blocked by:** 23 (Full keyboard: Kitty protocol, mouse, IME and compose), 24 (Selection and the text clipboard), 34 (Pasting a screenshot as a Drop)

**Status:** resolved

- [x] Automated smoke tests under headless Weston and Xvfb cover text and image clipboard, file drops, keyboard layouts, compose and IME.
- [x] A manual release checklist covers AlmaLinux 9 GNOME on Wayland, GNOME on X11, and KDE.
- [ ] Each release records the checklist's results.

## Comments

- M42 (branch `ticket/M42`): `cargo xtask ci display` (new CI job `display`) builds neno-platform's display tests in the builder image and runs them in `tools/images/display-almalinux-9` (Xvfb, Weston 8, setxkbmap, wl-clipboard): `x11_input` (US International, dead keys, compose, IME through XIM), `x11_drop`, `x11_image_paste`, `clipboard` on Xvfb, `display` on Xvfb and headless Weston, and the new `wayland_smoke`. All pass here (`wayland_smoke` 5 runs in a row).
- Deviation: Weston's headless backend has no seat (no keyboard, pointer or clipboard; EPEL doesn't ship the weston-test module), so `wayland_smoke` runs Weston on its X11 backend inside a private Xvfb (still no visible display) and types through XTEST: a German layout, a dead key, a compose sequence, wl-copy/wl-paste text both ways, a PNG paste, and files dragged from a second winit client (`start_drag`) onto the window. The headless backend still runs `display`.
- Unverified: IME on Wayland. Weston 8 offers text-input v1 only, which winit doesn't speak; IME is covered on X11 (XIM) and by checklist item K4 (ibus/fcitx on GNOME and KDE).
- Unverified: primary selection on Wayland (Weston 8 has no primary-selection protocol) and `title_bar` (maximising needs a window manager): checklist items C1 and S3.
- "Each release records the checklist's results": `docs/release-checklist.md` has the items (incl. those M23–M36, M27, M30, R08, T05 and T06 left for real desktops); `cargo xtask checklist new <id>` writes `docs/releases/<id>.md`, and `cargo xtask checklist check` / `cargo test -p xtask` fail while a recorded Release has an item without a result. No Release has been through it yet, so the box stays unticked until the first one is recorded.
- Resolved: merged into integration/all-specs in fee43d7 (branch ticket/M42); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
- Manual by design: the box stays unticked until the first Release records `docs/release-checklist.md` in `docs/releases/`. Validation fixes (50728dc, 3b4792d) added item E5.
