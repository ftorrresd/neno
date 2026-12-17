# 02: The command palette

**Spec:** `.scratch/command-palette/spec.md`

**What to build:** Ctrl+Shift+P opens a command palette in the current window. Typing fuzzy-searches neno's commands, with recent ones first and each one's key shown. Only commands that apply are listed, and nothing typed into the palette reaches the terminal.

**Blocked by:** 01 (Command registry and key bindings), neno-mvp 25 (Title bar and Tabs)

**Status:** ready-for-agent

- [ ] The palette opens with its bound key (Ctrl+Shift+P by default). Esc closes it and returns focus to the Tab.
- [ ] The search field supports IME and compose, and no keystroke reaches the terminal while the palette is open.
- [ ] Matching is fuzzy, with bonuses for consecutive letters and word starts. Recently used items rank first, and the 50 most recent are kept in the Workspace state file across restarts.
- [ ] Each command shows its first bound key from the current bindings.
- [ ] Up/Down, Ctrl+N/Ctrl+P and Tab/Shift+Tab move through the results, and Enter runs the highlighted one. These keys take priority over `[keys]` bindings while the palette is open.
- [ ] Only applicable commands are shown. Commands that need the Host are listed but disabled with 'Host not connected' while it isn't connected, and local commands keep working.
- [ ] The palette works in read-only Tabs.
- [ ] Golden images cover the result list and the disabled state.
