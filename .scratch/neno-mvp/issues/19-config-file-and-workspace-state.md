# 19: Config file and Workspace state

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The Client's Hosts and settings live in one hand-editable TOML file that is reloaded on save, and the Workspace lives in a small state file (ADR 0013). The `neno config` commands let users and agents find and check the file without guessing.

**Blocked by:** 13 (ssh_config support)

**Status:** resolved

- [x] Hosts and settings live in one TOML file in the XDG config home, reloaded when it is saved. An invalid file keeps the last good configuration in effect and reports the error.
- [x] A Host can be just an alias from `~/.ssh/config`.
- [x] A JSON Schema for the file is published. `neno config path`, `neno config check` (errors with line numbers) and `neno config schema` work without a display.
- [x] Programmatic edits keep the file's comments and formatting. Later tickets use this path: the 'Add host' form, the Theme picker and key bindings.
- [x] The Workspace state file is rewritten atomically.
- [x] There is no SQLite anywhere.

## Comments

- M19 (branch `ticket/M19`): `neno_client_core::config` and `::workspace`, and the new `neno` binary with `neno config path|check [FILE]|schema`. API and how to add a table: shared notes `config.md` and the `config` module docs.
- The file has only `[hosts.<name>]` (address, user, port, identity-file) so far. Settings arrive with the tickets whose behaviour they change (`[keys]`, `theme`, fonts, clipboard, Recipes), each as a field of `config/file.rs` with its own checks. Until then a programmatic edit that writes such a key is refused as invalid.
- Reload on save is verified at the library seam (`LiveConfig` + `ConfigWatcher`, tests in `config_reload.rs` and `config_watch.rs`). Showing the error in a window is for the GUI tickets.
- Any ssh_config alias works as a Host without an entry (`Host::alias`, `Host::resolve`), but nothing lists the aliases yet: the host picker (26) and Recipe checks (recipes 03) need that.
- `identity-file` acts like `ssh -i`, with two differences: ssh_config's default key files are still tried after it (`ssh -i` drops them), and it is used even when ssh_config sets `PubkeyAuthentication no`.
- The JSON Schema is published by `neno config schema`; no copy is checked in. A test checks it against the parser with sample files.
- "No SQLite": `crates/neno/tests/no_sqlite.rs` fails if any package in `Cargo.lock` has "sqlite" in its name. The runtime ELF audit belongs to ticket 39.
- Resolved: merged into integration/all-specs in 4530fd4 (branch ticket/M19); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
- Fix pass 7f55a47 (merged in 11c5e9e): a `theme` naming no Theme and a `[keys]` entry for a deleted Recipe are warnings, not errors; the rest of the file applies. 9243ece reads the file with a size cap.
