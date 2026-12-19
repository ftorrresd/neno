# The menu button, the Panel and Files

Status: ready-for-agent

The fifth spec of this design session, after `system-ssh`, `local-host`, `many-hosts-per-window` and `edit-config`, and before `changes-panel`. It uses the vocabulary in GLOSSARY.md (Panel, Files, Working directory, Transfer) and follows ADR 0021, which reverses the `neno-mvp` spec's "integrated remote file browser: P1 or later".

## Problem Statement

What's on the Host around my shell is invisible until I type commands.

- **Looking:** to look at a file I `cat` or `less` it, losing my screen.
- **Taking a file or folder:** I run `neno get`, which takes files but not folders.
- **Putting things there:** I drag files onto the Tab and hope they land in the right folder.
- **Pointing an agent at lines:** I copy the text, then type the file's path and line numbers by hand.

neno knows the directory my shell is in, yet shows me nothing of it.

## Solution

A menu button at the top right of every Window opens the menu: Changes, Files, New Window, Edit config file, Command palette and Quit neno.

**Files** opens the Panel on the right of the Window: a tree of the files under the visible Tab's working directory, on that Tab's Host.

- **Following the shell:** the Panel follows the shell when you `cd`, and refreshes at each prompt.
- **Viewing:** clicking a file shows it, read-only, with syntax highlighting in the Window's Theme.
- **Right-click:** downloads a file or folder to my Downloads folder, uploads files or folders into a folder through my desktop's file chooser, and copies paths.
- **Copy with reference:** copies the selected text with its file and line numbers, ready for a coding agent.

## User Stories

1. As a user, I want a menu button at the top right of the Window, so that neno's main actions are one click away.
2. As a user, I want the menu to hold Changes, Files, New Window, Edit config file, Command palette and Quit neno, so that I can find them without knowing their keys.
3. As a user, I want Files in a Panel on the right of the Window, so that I see the files next to my shell.
4. As a user, I want to drag the Panel's edge to resize it, so that I choose how much room the terminal keeps.
5. As a user, I want to widen the Panel to the whole Window and back, so that I can read a long file comfortably.
6. As a user, I want Ctrl+Shift+E to toggle Files, so that opening it is one key.
7. As a user, I want Esc to return focus to the terminal, so that I can go back to typing at once.
8. As a user, I want the Panel to show the visible Tab's working directory, on that Tab's Host, so that it's always about where I'm working.
9. As a user, I want the Panel to follow my shell when I `cd`, so that I never point it at a directory myself.
10. As a user, I want switching Tabs to switch the Panel to that Tab's Host and directory, so that the Panel always matches what I'm looking at.
11. As a user of a shell that doesn't report its directory, I want the Panel to use the Session's starting directory and say so, so that it still works.
12. As a user, I want the tree to start at the working directory, with a button to go up, so that I can look around without `cd`ing my shell.
13. As a user, I want every file listed, untracked and hidden files included, with hidden files looking like any other, so that nothing is concealed.
14. As a user, I want gitignored files dimmed, so that I can tell build output from source.
15. As a user, I want untracked and modified files marked (`U`, `M`) in the Theme's colours, so that I see what changed at a glance.
16. As a user whose Host has no `git`, I want the tree without marks or dimming, so that Files still works.
17. As a user, I want folders listed before files and names in natural order, so that the tree reads like my file manager.
18. As a user, I want folders loaded when I expand them, so that a huge directory doesn't stall the Panel.
19. As a user, I want the tree refreshed each time my shell shows a prompt, keeping the folders I expanded, so that a command's new files appear by themselves.
20. As a user, I want a refresh button, so that I can catch changes made by something else.
21. As a user, I want clicking a file to show it, read-only, with syntax highlighting in the Window's Theme colours, so that I can read code without leaving neno.
22. As a user, I want binary files and files over 5 MiB to offer Download instead of a view, so that the Panel never chokes.
23. As a user, I want to select text in the viewer and copy it, so that I can paste it anywhere.
24. As a user, I want "Copy with reference" to copy the file's path (relative to the working directory) and the selected lines, followed by the text in a fenced block tagged with its language, so that my coding agent knows exactly where it came from.
25. As a user, I want a one-line selection cited as `path:12` and a partial-line selection cited by whole lines but copied exactly, so that references are precise.
26. As a user, I want right-click → "Copy path" and "Copy relative path" on any file or folder, so that I can paste it into the shell or a message.
27. As a user, I want right-click → Download on a file to put it in my Downloads folder with a notice that opens the folder, so that grabbing a file is two clicks.
28. As a user, I want right-click → Download on a folder to copy it whole, keeping its layout, so that I can take a results directory home.
29. As a user, I want a folder of more than 1,000 files or 1 GiB to ask first, naming its size, so that I don't copy a `node_modules` by accident.
30. As a user, I want downloads never to overwrite a local file without asking, so that nothing of mine is lost.
31. As a user, I want right-click → "Upload here…" on a folder to open my desktop's file chooser, so that I pick files the way I always do.
32. As a user, I want to pick folders as well as files to upload, keeping their layout, so that a whole project folder can go up.
33. As a user without a desktop file chooser, I want to type a local path instead, so that uploading still works.
34. As a user, I want to drag files or folders from my file manager onto a folder in the tree to upload them there, so that dropping files lands exactly where I point.
35. As a user, I want uploads never to overwrite a Host file without asking, so that nothing on the Host is lost.
36. As a user, I want Panel Transfers to show the usual progress notices with Cancel and Retry, so that they behave like every other Transfer.
37. As a user on the Local Host, I want "Open", which opens the file in my desktop's default app, instead of Download and Upload, so that I'm not offered copies to the computer I'm on.
38. As a user, I want each Window to remember whether its Panel is open, which view it shows and its width, so that my layout survives restarts.
39. As a user, I want the terminal to reflow when the Panel opens or closes, so that programs see the right size.
40. As a user of an older Session Release, I want Files to work in that Tab too, so that it doesn't depend on when the Session started.
41. As a user, I want reading a file I'm not allowed to read to say "permission denied" on that entry, so that one unreadable file doesn't break the tree.
42. As a user, I want symbolic links shown with their targets, so that I know where they point.

## Implementation Decisions

- **The menu button** is drawn by neno's widget kit in the title bar, left of the window buttons, in the Theme's chrome colours. Its menu runs existing commands:
  - `panel.changes`, specified in `changes-panel`;
  - `panel.files`;
  - `window.new`;
  - `config.edit`;
  - the palette;
  - `app.quit`.
- **The Panel** is a region of the Window to the right of the terminal area, with a draggable divider and a widen-to-Window toggle.
  - **Size:** opening, closing or resizing it reflows the terminal. The Session is resized only when this Client has Control, as for any window resize.
  - **Focus:** it moves between the terminal and the Panel. Esc returns it to the terminal.
  - **Persistence:** the Workspace keeps, per Window, whether the Panel is open, its view and its width.
  - **Following the Tab:** it follows the visible Tab's Host and working directory, using the directory the worker reports to attachers at each prompt. Without one, it uses the Session's starting directory, with a note.
- **New bridge requests** belong to this Client's Release (ADR 0021), are announced as a capability, and are added to the schema without renumbering:
  - **Listing a directory:** each entry's name (raw bytes), kind, size, modification time, mode and link target, plus git's status (untracked, modified, ignored) when the directory is in a repository. Entries come in bounded pages within the 1 MiB frame limit.
  - **Reading part of a file:** bytes from an offset, so the viewer reads in chunks up to 5 MiB, with binary detection (a NUL byte in the first 8 KiB).
  - **Measuring a folder:** its file count and total size, for the big-folder question.
  - **How git runs:** read-only, with `GIT_OPTIONAL_LOCKS=0`, no pager and no prompts. Status covers untracked and ignored files. A Host without `git` just gets no marks.
  - **Errors:** a permission error or a vanished path is reported on that entry, not for the whole request.
- **The tree:**
  - **Loading:** lazy, one folder at a time when expanded.
  - **Order:** folders first, then natural name order.
  - **Display:** hidden files shown normally, gitignored files dimmed, `U` and `M` marks in the Theme's colours, symlinks shown with their targets.
  - **Navigation:** "Up" moves the tree's root to the parent without touching the shell.
  - **Refreshing:** at each prompt of the visible Tab's shell, and with the refresh button, keeping the expanded folders.
- **The viewer:**
  - **Where:** it shows in the Panel in place of the tree, with a way back to it.
  - **Highlighting:** syntect with its pure-Rust regex engine and its default grammars, choosing a grammar by file name and first line, coloured from the Window's Theme (no separate syntax themes).
  - **Selection:** the mouse selects text. Right-click offers Copy and Copy with reference.
- **Copy with reference** writes:

      <path relative to the working directory, `../` allowed>:<first line>[-<last line>]
      ```<language>
      <the selected text, exactly>
      ```

  The language is the grammar's usual name. "Copy path" copies the absolute path on the Host. "Copy relative path" copies the path relative to the working directory.
- **Downloads:** Transfers into the Downloads folder, where `neno get` puts files, with the existing progress, Cancel, Retry, SHA-256 checks and overwrite question.
  - **Folders:** Transfers gain folders, which keep their layout file by file. Symbolic links inside them are skipped and listed in the closing notice.
  - **Big folders:** a folder over 1,000 files or 1 GiB asks first, using the measure request.
- **Uploads:**
  - **Choosing files:** "Upload here…" uses the XDG Desktop Portal's FileChooser (several files, or a folder) through neno's own D-Bus code. Without a portal, it falls back to the existing Upload… path field.
  - **Dragging:** files or folders dragged onto a folder in the tree are uploaded into it as a Transfer, not a Drop.
  - **No overwriting:** nothing is overwritten on the Host without asking.
- **The Local Host:** Download and "Upload here…" aren't offered. "Open" uses the portal's OpenURI, falling back to `xdg-open`.
- **Keys and commands (ADR 0016):** `panel.files` is bound to Ctrl+Shift+E by default.
- **Licences:** syntect, fancy-regex and the bundled grammars get entries in `licenses/`. The Client's size budget (50 MiB) is checked by `ci perf`.
- **Docs:** ADR 0021, the glossary (updated), AGENTS.md, the configuration skill's `[keys]` defaults, and a release-checklist item for the portal's file chooser on GNOME and KDE.

## Testing Decisions

- A good test drives the app as a user does and asserts what the user gets: the tree's rows and marks, the viewer's text and colours, the clipboard's contents, the files that arrive in Downloads or on the Host, the questions asked. It doesn't inspect requests or internal state.
- **Seam 2, `WindowUi` and golden images:**
  - the menu button and its menu;
  - the Panel at several widths and widened;
  - the tree with dimmed, marked, hidden and symlinked entries;
  - the viewer highlighting a Rust and a Python file in two Themes;
  - a selection;
  - the context menus;
  - the big-folder question.
- **The app's headless window against the sandboxed Local Host and local bridges:**
  - **Following the shell:** the Panel follows `cd` through the shell integration's reports, and refreshes after a command creates a file.
  - **Switching:** switching Tabs switches the Panel.
  - **Copying:** Copy path, Copy relative path and Copy with reference, checked against the window's own clipboards.
  - **Downloads:** a file and a folder downloaded into a sandboxed Downloads folder; a big folder asks; an existing file asks before being overwritten.
  - **Uploads:** through the typed-path fallback, and by a drag onto a folder (`FilesDropped`).
  - **The Local Host:** "Open" is offered instead of the Transfer actions.
- **`neno-server`'s bridge tests** for the new requests:
  - names with odd bytes, a permission-denied entry, a symlink loop, paging through a huge directory;
  - git status on a sandbox repository, and no marks when `git` is off PATH;
  - reading never creates `index.lock` or changes the index.
- **A container test** of folder Transfers on a real Host (`…_on_almalinux_9`). The container Host images gain `git`.
- **The new messages** join the protocol fuzz target.
- **The walkthrough** gains a step: opening Files, viewing a file, downloading a folder.
- **Prior art:**
  - the app's Transfer, Drop and clipboard tests;
  - `tests/common/window.rs`;
  - the golden images of the title bar and dialogs;
  - `neno-server`'s transfer and file tests.

## Out of Scope

- Editing files from the Panel, or opening them in an editor Tab.
- Deleting, renaming or moving files on the Host.
- Searching the tree or file contents.
- Changes, which is the `changes-panel` spec.
- Following symbolic links when downloading a folder.
- Thumbnails or image previews.

## Further Notes

- **A UI choice made here:** the viewer replaces the tree inside the Panel rather than splitting it. Widen the Panel for long files.
- **What this needs from the earlier specs:** `many-hosts-per-window` adds the `window.new` command and `edit-config` adds `config.edit`, both of which the menu lists. `system-ssh` makes sure this Client's Release is installed on every Host.
