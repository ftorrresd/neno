# 07: Files on the Local Host

**What to build:** On a Local Host Tab, Files offers "Open", which opens the file in the desktop's default app, instead of Download and "Upload here…".

**Blocked by:** 01 (Tracer: the menu button and Files), local-host 01 (Tracer: neno opens on the Local Host)

**Status:** ready-for-agent

- [ ] "Open" uses the portal's OpenURI, falling back to `xdg-open`.
- [ ] A headless test checks the Local Host's context menu.
