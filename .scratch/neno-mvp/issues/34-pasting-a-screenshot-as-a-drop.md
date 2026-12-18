# 34: Pasting a screenshot as a Drop

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Ctrl+Shift+V with only an image on the clipboard saves the image on the Host as a Drop and types its path, so screenshots can be handed to a remote agent. Ctrl+V is left alone.

**Blocked by:** 24 (Selection and the text clipboard), 33 (Drops by drag and drop)

**Status:** resolved

- [x] Ctrl+Shift+V with only an image on the clipboard creates a PNG Drop and types its path, following the rules from ticket 33.
- [x] With text on the clipboard, Ctrl+Shift+V pastes text as before.
- [x] Ctrl+V is never intercepted, so vim's visual-block mode keeps working.
- [ ] It works on GNOME Wayland, KDE and X11.

## Comments

- Verified at Seam 2 (`crates/neno/tests/image_paste.rs`) and on X11 under a private Xvfb (`NENO_DISPLAY_TESTS=1 cargo test -p neno-platform --test x11_image_paste`: a 1 MiB PNG, a BMP-only and a non-PNG offer refused, text preferred over an image) and XWayland in WSLg (`--test clipboard`). "Works on GNOME Wayland, KDE and X11" left unticked: Wayland image reads were not exercised (no way to set a Wayland selection headlessly; WSLg's clipboard held no image), GNOME/KDE untested — release checklist.
- Only `image/png` is taken; a clipboard with only other image formats gets a banner ("isn't a PNG image") rather than a conversion. Images are bounded to 64 MiB (`MAX_CLIPBOARD_IMAGE`) and must start with the PNG signature and IHDR; never decoded. winit reads the whole selection into memory before neno sees it, so the bound limits what neno keeps and uploads, not what winit reads.
- File name is `screenshot-YYYY-MM-DD-HHMMSS.png` in UTC; KeepBoth puts a second one of the same second beside it (`-1`).
- Resolved: merged into integration/all-specs in fee43d7 (branch ticket/M34); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
- Manual by design: GNOME Wayland and KDE are release checklist item C3 (`docs/release-checklist.md`); the box stays unticked.
