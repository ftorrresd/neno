# 01: Command registry and key bindings

**Spec:** `.scratch/command-palette/spec.md`

**What to build:** Every neno action becomes a command with a stable ID, and users choose which keys run which commands in the config file's `[keys]` table (ADR 0016). Keys neno doesn't claim always reach the program in the terminal. Shortcuts from earlier GUI work move onto the registry, and later tickets register their commands here.

**Blocked by:** neno-mvp 19 (Config file and Workspace state), neno-mvp 20 (Configuration skill for coding agents), neno-mvp 21 (A window shows a live Session)

**Status:** ready-for-agent

- [ ] Each command has a stable dotted ID (such as `tab.new`), a title, an optional value step, a check for whether it applies, and a flag saying whether it needs the Host connected. A renamed command keeps its old ID as an alias.
- [ ] The `[keys]` table maps a command ID to one key or a list of keys. An empty list unbinds the command, and its key then reaches the terminal.
- [ ] The default bindings are the MVP spec's shortcuts plus Ctrl+Shift+P for the palette. None of them uses a key terminal programs rely on.
- [ ] Bindings match the character a key types on the current keyboard layout. Every binding is a single key combination.
- [ ] Bindings reload when the config file is saved. An invalid table keeps the last good bindings and shows the error.
- [ ] `neno config check` reports a key bound to two commands and unknown IDs, and suggests the new ID for an alias.
- [ ] `neno config schema` lists every ID and alias. The configuration skill covers key bindings, and CI checks its examples.
- [ ] Test: after unbinding a command, its key reaches a test program inside a Session.
