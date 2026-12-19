# Edit the config file

Status: ready-for-agent

The last of four specs, after `system-ssh`, `local-host` and `many-hosts-per-window`. It needs the Local Host. It uses the vocabulary in GLOSSARY.md and follows ADRs 0013 (the config is a file) and 0016 (command IDs).

## Problem Statement

"Show config file location" tells me where the config file is and stops there. To change a setting I have to open another terminal, find the path and start my editor, though I'm already in a terminal program.

## Solution

"Edit config file" opens the config file in my editor, in a new Tab on the Local Host in the current Window. The editor is `$VISUAL`, else `$EDITOR`, else `vi`, else `nano`. When I quit the editor the Tab closes, and neno applies the saved file as it already does. If the file doesn't exist yet, neno creates it first with a short header.

## User Stories

1. As a user, I want "Edit config file" in the palette, so that changing a setting starts from neno.
2. As a user, I want it to open my own editor, `$VISUAL` first, then `$EDITOR`, so that I edit with the tool I know.
3. As a user without `$VISUAL` or `$EDITOR`, I want `vi`, and failing that `nano`, so that something sensible always opens.
4. As a user with neither variable set and neither editor installed, I want to be shown the file's location, as today, so that I can still find it.
5. As a user, I want the editor to open in a new Tab of the Window I'm in, so that I don't lose my place.
6. As a user, I want that Tab to close when I quit the editor, so that it leaves nothing behind.
7. As a user, I want an editor setting with arguments, such as `EDITOR="code --wait"` or `EDITOR="nvim -u NONE"`, to work, so that my usual setting needn't change.
8. As a user of a graphical editor that returns at once, I want the Tab to close at once while the editor stays open, so that neno doesn't wait on it.
9. As a user, I want neno to apply the file when I save it, as it already does, so that I see the change while still editing.
10. As a user whose config file doesn't exist yet, I want neno to create it, and its folder, with a short comment saying what the file is and that `neno config check` checks it, so that I'm not dropped into an empty, unnamed buffer.
11. As a user whose saved file has an error, I want neno's existing banner naming the line, while it keeps the last good settings, so that a typo never breaks my terminal.
12. As a user who bound `config.show_path` in `[keys]`, I want that binding to open the editor now, so that my config keeps working.
13. As a user, I want the palette to list "Edit config file" and no longer "Show config file location", so that there's one obvious command.
14. As a user, I want a path with spaces or odd characters to reach the editor intact, so that unusual home directories work.
15. As a user with a coding agent, I want the configuration skill to mention "Edit config file", so that the agent can point me to it.
16. As a user, I want to bind a key to `config.edit` in `[keys]`, so that editing the config can be one keystroke.

## Implementation Decisions

- **A new command,** `config.edit` "Edit config file", available everywhere (no Tab needed). `config.show_path` stays valid in `[keys]` as another name for `config.edit` (ADR 0016's IDs are stable), and the palette no longer lists it.
- **Choosing the editor:** the Client picks it from its own environment, which the Local Host's Sessions inherit: `$VISUAL` if set and non-empty, else `$EDITOR`, else `vi` if on PATH, else `nano` if on PATH. With none of these, the command shows today's location dialog.
- **Running it:** the command creates a new Local Host Session, in a new Tab of the current Window, with one command for the worker to type: `exec EDITOR 'PATH'`.
  - The editor setting is inserted as shell words, so arguments work. The path is single-quoted for the shell.
  - This reuses the existing mechanism for a new Session's commands (ADR 0017: typed once at the shell's prompt, never stored).
  - Because of `exec`, the editor replaces the shell, so the Session Ends when the editor exits, and the Tab closes as for any Ended Session.
  - A shell without neno's integration gets the command listed in a banner instead, as for Recipes. The Local Host's bash and zsh have the integration.
- **A missing file:** before the Session starts, the Client creates the file and any missing parent folders, holding a short commented header: what the file is, that neno applies it on save, and that `neno config check` checks it. An existing file is never touched.
- **Reloading** is the existing `ConfigWatcher`/`LiveConfig` path: saving applies the file, and an error shows the existing banner while the last good configuration stays in effect.
- **Docs:** the configuration skill and AGENTS.md mention `config.edit`. The command registry's tests keep `config.show_path` resolvable.

## Testing Decisions

- A good test drives the app's headless window and asserts what a user sees: a new Tab on the Local Host, the file the editor was given, the Tab gone after the editor exits, the config applied, the location dialog when there's no editor.
- **The seam** is the app's headless window against a sandboxed Local Host (from `local-host`). A fake editor, a small script named by `EDITOR` in the Client's environment, records its arguments, appends a setting and exits.
- **Cases:**
  - `$VISUAL` preferred over `$EDITOR`;
  - an editor setting with arguments;
  - a path with a space;
  - the fallback to `vi` and to `nano`, with fake programs on PATH;
  - no editor at all shows the location dialog;
  - a missing file is created with its header and parent folder;
  - the Tab closes when the fake editor exits, and the setting it wrote is applied;
  - a `[keys]` binding of `config.show_path` runs the edit.
- **Prior art:** the app's palette and config-reload tests, the Recipe command tests (commands typed at a prompt), and the command registry's tests of IDs and default keys.

## Out of Scope

- A settings screen.
- Opening the file with the desktop's default application (`xdg-open`).
- Editing Theme files or `~/.ssh/config` from neno.
- Keeping the editor's command out of the shell's history: it is typed at the prompt like a Recipe's commands.

## Further Notes

- **Shell history:** the `exec` line may appear in the local shell's history, like any command a Recipe types.
- **Before `many-hosts-per-window`:** if this ships first, the Tab opens in the Local Host's own window instead of the current Window. The planned order avoids that.
