# 06: Upload here

**What to build:** Right-click → "Upload here…" on a folder opens the desktop's file chooser through the XDG Desktop Portal (files or a folder) using neno's own D-Bus code, falling back to a typed local path. Dragging files or folders onto a folder in the tree uploads them there. Nothing is overwritten on the Host without asking.

**Blocked by:** 05 (Folder Transfers and Download)

**Status:** ready-for-agent

- [ ] The portal's FileChooser is called over neno's D-Bus code; without a portal, the existing Upload… path field appears.
- [ ] Headless tests: an upload through the typed-path fallback, and a drag onto a folder (`FilesDropped`).
