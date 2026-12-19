# 01: Tracer: the menu button and Files

**What to build:** A menu button at the top right of every Window opens the menu (Changes, Files, New Window, Edit config file, Command palette, Quit neno, as those commands exist). Files opens the Panel on the right: the tree of the visible Tab's working directory on its Host, loading folders as they open, following `cd`, refreshing at each prompt and with a button. Ctrl+Shift+E toggles it, Esc returns to the terminal, and the Panel can be resized, widened to the whole Window, and is remembered per Window.

**Blocked by:** many-hosts-per-window 01 (Prefactor: Windows separate from Connections)

**Status:** ready-for-agent

- [ ] A new bridge request lists a directory in bounded pages (name as bytes, kind, size, time, mode, link target), reporting errors per entry; it is announced as a capability.
- [ ] The tree starts at the working directory, with "Up" moving its root; folders first, natural order; hidden files shown normally; symlinks with their targets.
- [ ] Without a reported directory, the Session's starting directory is used, with a note.
- [ ] Headless window tests: the Panel follows `cd`, refreshes after a command creates a file, switches with the visible Tab.
- [ ] Golden images of the menu button, its menu and the Panel; the Workspace keeps the Panel per Window; ADR 0021 holds.
