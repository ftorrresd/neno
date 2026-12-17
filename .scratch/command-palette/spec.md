# Command palette and key bindings

Status: ready-for-agent

Part of the neno MVP, milestone 3 (GUI). It uses the vocabulary in GLOSSARY.md and follows ADRs 0013, 0014 and 0016. The MVP spec already promises "a command palette for every neno action" (its story 53); this spec defines that palette and the key bindings around it. The "Theme…" step is specified in the `themes` spec.

## Problem Statement

neno has a growing list of actions: naming a Session, Terminate, Detach, Upload…, Download…, Theme…, Update neno-server, Move, take back Control, show the config file location.

- **Too many shortcuts.** I won't remember a shortcut for every action, and I don't want to reach for a menu.
- **Getting around by name.** With many Tabs, detached Sessions and several Hosts, I want to jump to the one I mean by typing its name.
- **My keys, not neno's.** Many terminals and editors open a palette with Ctrl+P, and I may want that. But my shell uses Ctrl+P for the previous command, vim uses it for completion and fzf uses it to move up, so a terminal that grabs Ctrl+P breaks them. I need to decide which keys neno takes and which reach my programs.

## Solution

- **One shortcut.** Ctrl+Shift+P opens the command palette in the current window. Binding it to Ctrl+P instead takes one line in the config file.
- **One search box.** Typing fuzzy-searches every neno command, the window's open Tabs, the Host's detached and Interrupted Sessions, and my other Hosts. Recently used items come first, and every command shows its current key.
- **Values in the same box.** Commands that need a value, such as a new name, a remote path or a Theme, continue as a second step in the same box.
- **Only what applies.** Commands that can't run right now are hidden. Commands that need the Host are shown disabled, with the reason, while the Host isn't connected.
- **Stable command IDs.** Every command has a stable ID, which is what the config file's `[keys]` table, the command palette and the configuration skill all use. I can give a command several keys, or none, which frees the key for my programs.

## User Stories

### Opening and closing

1. As a neno user, I want Ctrl+Shift+P to open the command palette in the current window, so that every action is one shortcut away.
2. As a user who prefers Ctrl+P, I want to bind the palette to Ctrl+P with one line in my config file, so that I can use the key I'm used to.
3. As a bash, vim or fzf user, I want Ctrl+P to reach my programs by default, so that history, completion and list navigation keep working.
4. As a user, I want Esc to close the palette and return focus to the Tab, so that I can back out at any time.
5. As a keyboard user, I want my typing to go straight into the palette's search field, with IME and compose working, so that I can search in my own language.
6. As a user, I want keystrokes typed into the palette never to reach the terminal, so that searching never sends stray input to a shell.
7. As a user in a read-only Tab, I want the palette to work as usual, so that I can still run commands that don't need Control.

### Finding things

8. As a user, I want every neno action available in the palette, so that I never need to remember a shortcut.
9. As a user, I want fuzzy matching, so that typing "trm" finds "Terminate session".
10. As a user, I want recently used items first, so that what I do often takes only a keystroke or two.
11. As a user, I want my recent items remembered across restarts, so that the palette keeps learning my habits.
12. As a user, I want each command to show its current key, so that I learn the shortcuts as I go.
13. As a user who changed key bindings, I want the palette to show my bindings rather than the defaults, so that what I see is what works.
14. As a user with many Tabs, I want the palette to match open Tabs by name or title and switch to the one I pick, so that I can jump straight to it.
15. As a user, I want the palette to match this Host's detached and Interrupted Sessions and attach the one I pick in a new Tab, so that re-attaching is quick.
16. As a user, I want the palette to match my other Hosts and open or focus the window of the one I pick, so that I can move between Hosts from the keyboard.
17. As a user, I want results grouped by kind, commands first, so that I can tell what each result will do.

### Moving through results

18. As a keyboard user, I want Up/Down, Ctrl+N/Ctrl+P and Tab/Shift+Tab to move through the results, so that my usual list keys work.
19. As a user, I want Enter to run the highlighted item, so that one key completes the action.

### Commands that need a value

20. As a user, I want commands that need a value (Rename session, Upload…, Download…, Theme…) to continue in the same box, so that I never switch to a separate dialog.
21. As a user, I want Esc in a value step to go back to the result list, so that I can change my mind without starting over.
22. As a user renaming a Session, I want the current name filled in, so that I can edit it rather than retype it.
23. As a user choosing a Theme, I want the value step to preview each Theme as I move through the list, so that I can compare them.

### Only what applies

24. As a user, I want only the commands that apply right now, so that the list isn't cluttered with things that can't run.
25. As a user in a read-only Tab, I want "Take back Control" offered, so that I can find it the moment I need it.
26. As a user with a Session on an older Release, I want "Move to <release>" offered for that Session, so that I can find it.
27. As a user whose Host isn't connected, I want commands that need the Host listed but disabled with "Host not connected", so that I understand why they won't run.
28. As a user whose Host isn't connected, I want local commands (Theme…, the host picker, showing the config file location) to keep working, so that neno stays usable.

### Key bindings

29. As a user, I want a `[keys]` table in my config file that maps commands to keys, so that every shortcut is configured in one place.
30. As a user, I want to give a command several keys, so that I can keep the default and add my own.
31. As a user, I want to unbind a command so that its key goes to the program in the terminal, so that neno never shadows a key I need.
32. As a user, I want `neno config check` to report a key bound to two commands, and any unknown command ID, so that mistakes are caught before they confuse me.
33. As a user, I want key binding changes to apply when I save the config file, so that I can try bindings without restarting.
34. As a user, I want a broken `[keys]` table reported in the window while the last good bindings stay in effect, so that a typo never leaves me without shortcuts.
35. As a user installing a newer neno, I want old command IDs to keep working after a command is renamed, so that my config file never breaks.
36. As a coding agent, I want `neno config schema` to list every command ID, so that I can write key bindings without guessing.
37. As a user who prefers agents, I want the configuration skill to cover key bindings, so that I can say "bind the palette to Ctrl+P" and have it done correctly.

## Implementation Decisions

### Commands (ADR 0016)

- **The command registry.** Every neno action is a command with:
  - a stable dotted ID, such as `tab.new`, `session.terminate` or `theme.choose`
  - a title shown in the palette
  - an optional value step
  - a check for whether it applies to the window's current state
  - a flag saying whether it needs the Host to be connected
- **What's registered.** The registry covers every action in the MVP spec: the default shortcuts, the palette-only commands, and the commands from the themes spec.
- **Renaming.** A renamed command keeps its old ID as an alias. `neno config check` accepts aliases and suggests the new ID.
- **Schema.** `neno config schema` lists every command ID and alias, and the configuration skill documents the `[keys]` table from it.

### Key bindings

- **The `[keys]` table.** It maps a command ID to one key or a list of keys. An empty list unbinds the command, and its key then reaches the program in the terminal.
- **Defaults.** The defaults are the shortcuts in the MVP spec. The palette command is bound to Ctrl+Shift+P. Every default uses a combination that terminal programs don't rely on (ADR 0016).
- **Conflicts.** `neno config check` reports a key bound to two commands, and any unknown command ID.
- **Applying changes.** Bindings reload when the config file is saved. An invalid table keeps the last good bindings in effect, and the window shows the error.
- **Where keys go.** A key bound to a command is handled by neno, and every other key goes to the terminal, as in the MVP spec.

### The palette

- **Per window.** Each window has its own palette, built from the widget kit (ADR 0014): a text field with IME, and a grouped result list.
- **Keys while open.** The palette's own keys take priority over `[keys]` bindings: Up/Down, Ctrl+N/Ctrl+P and Tab/Shift+Tab move, Enter runs and Esc closes or goes back. No keystroke reaches the terminal while the palette is open.
- **Result kinds,** shown in this order:
  - commands that apply
  - the window's open Tabs: switch to the Tab
  - the Host's detached and Interrupted Sessions: attach in a new Tab, Recovering an Interrupted Session as the MVP spec describes
  - other Hosts: open or focus their window, as choosing them in the host picker does
- **Matching and ranking.** Matching is fuzzy over the item's title, with bonuses for consecutive letters and word starts. Recently used items get a boost.
- **Recent items.** The recent list holds the latest 50 entries and is kept in the Workspace state file, so it survives restarts.
- **Keys shown.** Each command shows its first bound key from the current bindings, not the defaults.
- **Value steps.** A value step replaces the result list in the same box: a text field for names and remote paths, or a list for Themes. Enter confirms, and Esc goes back one step. Rename fills in the current name. The Theme step's live preview is defined in the `themes` spec.
- **Hidden or disabled.** Commands that don't apply are hidden. For example, "Take back Control" appears only in a read-only Tab, and "Move to <release>" only for a Session on an older Release. While the Host isn't connected, commands that need it are listed but disabled, with the reason "Host not connected". Local commands keep working.

## Testing Decisions

- **What a good test is.** As in the MVP spec: test behaviour through a public seam and assert what the user or a program in a Session would observe, never internal structure.
- **Seam 2, widened: the Client above the platform layer.** Driven by synthetic key and text events, and checked through rendered frames, the config file on disk, and Sessions on the container Hosts. A test program inside a Session records the bytes it receives. Scenarios:
  - Ctrl+Shift+P opens the palette, with golden images of the result list, the value steps and the disabled state
  - with Ctrl+P bound to the palette, Ctrl+P opens it
  - with nothing bound to Ctrl+P, the test program receives Ctrl+P
  - with a command unbound, its old key reaches the test program
  - nothing typed into the palette reaches the test program
  - fuzzy matching and ranking, using fixed command sets and recent lists, with the recent order surviving a restart through the Workspace state file
  - shown keys follow custom bindings
  - choosing a Tab switches to it, choosing a detached Session attaches it in a new Tab, choosing an Interrupted Session Recovers it, and choosing another Host opens or focuses its window
  - Rename fills in the current name and renames the Session on the Host
  - Esc in a value step goes back to the list
  - a read-only Tab offers "Take back Control"
  - a disconnected Host shows its commands disabled with the reason, while local commands still run
- **Seam 3: the `neno config check` CLI.** A key bound to two commands, unknown command IDs, accepted aliases with the new ID suggested, and `neno config schema` listing every command.
- **CI checks:** every registered command appears in the schema, and the configuration skill's key-binding examples pass `neno config check`.
- **Prior art.** neno has no tests yet; these scenarios join the MVP spec's Seam 1 and Seam 2 harnesses.

## Out of Scope

- Running palette commands from the command line, including the programmatic session CLI (P1 in the MVP spec).
- Searching terminal output (terminal search is P1).
- Multi-key chords such as Ctrl+K Ctrl+S. Every binding is a single key combination.
- User-defined commands, macros, or bindings that send text to the terminal.
- A settings screen, or a key-binding editor (ADR 0013).
- Moving the host picker into the palette. The host picker stays, because it holds the "Add host" form.

## Further Notes

- **Milestone.** The palette ships in milestone 3 (GUI), together with Themes.
- **Assumptions made while writing this spec,** not settled in the grilling:
  - Bindings match the key's character on the current keyboard layout, so Ctrl+Shift+P means the key that types P, as in most desktop apps. Physical-key bindings can be added later.
  - Every binding is a single key combination, with no chords and no macros.
  - The recent list holds 50 entries.
