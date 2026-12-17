# 19: Config file and Workspace state

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The Client's Hosts and settings live in one hand-editable TOML file that is reloaded on save, and the Workspace lives in a small state file (ADR 0013). The `neno config` commands let users and agents find and check the file without guessing.

**Blocked by:** 13 (ssh_config support)

**Status:** ready-for-agent

- [ ] Hosts and settings live in one TOML file in the XDG config home, reloaded when it is saved. An invalid file keeps the last good configuration in effect and reports the error.
- [ ] A Host can be just an alias from `~/.ssh/config`.
- [ ] A JSON Schema for the file is published. `neno config path`, `neno config check` (errors with line numbers) and `neno config schema` work without a display.
- [ ] Programmatic edits keep the file's comments and formatting. Later tickets use this path: the 'Add host' form, the Theme picker and key bindings.
- [ ] The Workspace state file is rewritten atomically.
- [ ] There is no SQLite anywhere.
