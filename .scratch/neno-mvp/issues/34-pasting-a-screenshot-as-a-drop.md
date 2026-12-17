# 34: Pasting a screenshot as a Drop

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Ctrl+Shift+V with only an image on the clipboard saves the image on the Host as a Drop and types its path, so screenshots can be handed to a remote agent. Ctrl+V is left alone.

**Blocked by:** 24 (Selection and the text clipboard), 33 (Drops by drag and drop)

**Status:** ready-for-agent

- [ ] Ctrl+Shift+V with only an image on the clipboard creates a PNG Drop and types its path, following the rules from ticket 33.
- [ ] With text on the clipboard, Ctrl+Shift+V pastes text as before.
- [ ] Ctrl+V is never intercepted, so vim's visual-block mode keeps working.
- [ ] It works on GNOME Wayland, KDE and X11.
