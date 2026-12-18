# 02: The command palette

**Spec:** `.scratch/command-palette/spec.md`

**What to build:** Ctrl+Shift+P opens a command palette in the current window. Typing fuzzy-searches neno's commands, with recent ones first and each one's key shown. Only commands that apply are listed, and nothing typed into the palette reaches the terminal.

**Blocked by:** 01 (Command registry and key bindings), neno-mvp 25 (Title bar and Tabs)

**Status:** resolved

- [x] The palette opens with its bound key (Ctrl+Shift+P by default). Esc closes it and returns focus to the Tab.
- [x] The search field supports IME and compose, and no keystroke reaches the terminal while the palette is open.
- [x] Matching is fuzzy, with bonuses for consecutive letters and word starts. Recently used items rank first, and the 50 most recent are kept in the Workspace state file across restarts.
- [x] Each command shows its first bound key from the current bindings.
- [x] Up/Down, Ctrl+N/Ctrl+P and Tab/Shift+Tab move through the results, and Enter runs the highlighted one. These keys take priority over `[keys]` bindings while the palette is open.
- [x] Only applicable commands are shown. Commands that need the Host are listed but disabled with 'Host not connected' while it isn't connected, and local commands keep working.
- [x] The palette works in read-only Tabs.
- [x] Golden images cover the result list and the disabled state.

## Comments

- G03 (groundwork, branch `ticket/G03`): the display-free core is in `crates/neno-commands`, with tests at its public API: fuzzy matching with word-start and consecutive bonuses; ranking grouped by kind, with a boost for recent items; the recent list (50, serde for the Workspace state file); `Registry::palette_commands()`, which lists the commands that apply, with their first bound key and "Host not connected" when disabled; and `KeyBindings::route()`, which gives the palette keys (Up/Down, Ctrl+N/Ctrl+P, Tab/Shift+Tab, Enter, Esc) priority while the palette is open and never routes to the terminal then. Still to do here: the palette widget with IME, focus, saving the recent list, golden images, and the Seam 2 tests. API notes: `notes/commands-core.md`. No boxes ticked.

- G04 (groundwork, branch `ticket/G04`): the palette widget is `ListPicker::with_search` in `crates/neno-render/src/ui/`: a search field with IME preedit, grouped rows with headers, key hints right-aligned, matched characters in bold (from `FuzzyMatch::positions`), disabled rows dimmed with their reason, scrolling, and "No matches". `WindowUi::key` sends the palette keys to it first and lets bound commands run, and nothing typed reaches the terminal while it is open (`tests/ui_window.rs`). Golden images: `tests/golden/ui_picker_palette_*` (Tokyo Night, Catppuccin Latte), `ui_picker_no_matches_catppuccin_latte`, `ui_picker_theme_scale_2`. Still to do here: opening it from the command, filling it from `Registry::palette_commands()` and the recent list, running the chosen command, and Seam 2 tests. API notes: `notes/widgets.md`. No boxes ticked.

- P02 (branch `ticket/P02`): the palette is `crates/neno/src/app/connection/palette.rs`, the recent list `neno::app::RecentList` (Workspace state file `recent`); Seam 2 tests in `crates/neno/tests/palette.rs`, goldens `crates/neno/tests/golden/palette_{results,host_not_connected}.png`.
- Unverified: IME and compose only with synthetic `ImePreedit`/`ImeCommit` events (the platform path to them is M23's, verified there); no real input method or display was used for the palette.
- Deviation: `palette.open` itself isn't listed in the palette (running it from there only closes it). Commands whose tickets haven't added their `run_command` arm yet (host picker, Terminate, Update, Theme…, config location, Transfers, Recipes) are listed and recorded as recent, but choosing one only closes the palette. A local command running while the Host isn't connected is tested as the palette running it ("Show config file location"); its effect belongs to ticket 31.
- Read-only Tabs: tested by another Client taking Control; "Take back Control" isn't offered yet, because `command_context` doesn't fill `TabContext::read_only` (MVP ticket 29).
- Resolved: merged into integration/all-specs in bb104ec (branch ticket/P02); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
