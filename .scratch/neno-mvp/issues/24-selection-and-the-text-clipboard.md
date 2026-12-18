# 24: Selection and the text clipboard

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Copying and pasting work as in other terminals, and a yank inside a remote vim lands on the local clipboard.

**Blocked by:** 04 (The worker answers terminal queries), 21 (A window shows a live Session)

**Status:** resolved

- [x] Mouse selection works, including word and line selection.
- [x] Ctrl+Shift+C copies and Ctrl+Shift+V pastes. Pasted text is sent as a bracketed paste when the program has enabled it.
- [x] OSC 52 clipboard writes from a Session reach the local clipboard when this Client holds Control.
- [x] Clipboard writes can be turned off per Host in the config file.
- [x] Programs can never read the local clipboard.

## Comments

- Verified headless (Seam 2, `crates/neno/tests/clipboard.rs`) and in neno-vt/golden tests; the platform's clipboard round trip ran on X11 (WSLg, Xvfb). Pointer events from a real display, real GNOME/KDE desktops and Weston were not checked.
- On Wayland a clipboard write (Ctrl+Shift+C, OSC 52) before this process's first key press or click waits for that input: the compositor wants an input serial.
- A selection also goes on the primary selection, and the middle button pastes it, as in other Linux terminals. Ctrl+Alt drags a block. While a program takes mouse reports, only a Shift drag selects (reports themselves are ticket 23).
- Copy and paste are the `clipboard.copy` and `clipboard.paste` commands, so the `[keys]` table rebinds them. Paste also checks Control itself; the command context doesn't know about Control yet (ticket 29).
- Pastes over 192 KiB are refused with a message on stderr (the worker drops input larger than its 256 KiB queue); no in-window notice yet.
- Not built: autoscroll while dragging past the edge and selecting in scrollback (no scrollback scrolling yet), paste confirmation.
- `neno-platform` got a minimal `Event::Pointer` for this ticket; ticket 23 extends it.
- Resolved: merged into integration/all-specs in fd93f09 (branch ticket/M24); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
