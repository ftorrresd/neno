# 01: Command registry and key bindings

**Spec:** `.scratch/command-palette/spec.md`

**What to build:** Every neno action becomes a command with a stable ID, and users choose which keys run which commands in the config file's `[keys]` table (ADR 0016). Keys neno doesn't claim always reach the program in the terminal. Shortcuts from earlier GUI work move onto the registry, and later tickets register their commands here.

**Blocked by:** neno-mvp 19 (Config file and Workspace state), neno-mvp 20 (Configuration skill for coding agents), neno-mvp 21 (A window shows a live Session)

**Status:** resolved

- [x] Each command has a stable dotted ID (such as `tab.new`), a title, an optional value step, a check for whether it applies, and a flag saying whether it needs the Host connected. A renamed command keeps its old ID as an alias.
- [x] The `[keys]` table maps a command ID to one key or a list of keys. An empty list unbinds the command, and its key then reaches the terminal.
- [x] The default bindings are the MVP spec's shortcuts plus Ctrl+Shift+P for the palette. None of them uses a key terminal programs rely on.
- [x] Bindings match the character a key types on the current keyboard layout. Every binding is a single key combination.
- [x] Bindings reload when the config file is saved. An invalid table keeps the last good bindings and shows the error.
- [x] `neno config check` reports a key bound to two commands and unknown IDs, and suggests the new ID for an alias.
- [x] `neno config schema` lists every ID and alias. The configuration skill covers key bindings, and CI checks its examples.
- [x] Test: after unbinding a command, its key reaches a test program inside a Session.

## Comments

- G03 (groundwork, branch `ticket/G03`): the display-free core is in `crates/neno-commands`, with tests at its public API: the registry with stable IDs, aliases, conditions, the needs-Host flag, value steps and the built-in commands; `[keys]` parsing (dotted IDs, lists, `[]` to unbind); defaults (Ctrl+Shift+P for the palette); `check()` for unknown IDs, conflicts, malformed keys and aliases; `apply()`, which keeps the last good bindings; and `route()` from an abstract `KeyEvent` (the key's character on the layout). Still to do here: wiring into the config file and its reload, line numbers, `neno config check|schema`, the skill and its CI check, the platform `KeyEvent` mapping, and the Session test. API notes: `notes/commands-core.md`. No boxes ticked.
- P01 (branch `ticket/P01`): `[keys]` is a field of the config file (`neno_client_core::config`, `config/keys.rs`): `Config::keys`, `Config::commands()` (the built-in registry plus `recipe.open.<name>` for each Recipe, so Recipes are already bindable; recipes 05 only runs them) and `Config::key_bindings()`. Problems carry lines and columns: unknown IDs (with the closest ID when one is a typo away), malformed keys (at the list item), a command listed twice, and a key bound twice (at the last binding in the file, naming commands that have it by default and how to unbind them); an old ID is a warning naming the new one. Both `"palette.open" = …` and unquoted `palette.open = …` work, and the schema lists every ID and alias in both forms, plus `recipe.open.<name>` as a pattern.
- P01: the app keeps the config file in `neno::app::AppConfig` (LiveConfig + watcher + `Commands`); every save reloads it and `Connection::configure` hands it to each window. A bound key's press goes to `Connection::run_command` (availability checked; it runs nothing yet: each command's ticket adds its arm there), and its repeats and release never reach the terminal either.
- P01, deviation: the window shows a bad config file in its title (`<host> — neno — config file error (`neno config check` shows it)`, the full text on stderr and in `Connection::config_problem()`), not in a banner: the title bar and banners come with MVP 25, which should show `config_problem()` as a Warning `Banner`.
- P01, unverified: no built-in command has been renamed yet, so the alias warning and the schema's `deprecated` entries are tested on a registry of their own (unit tests in `config/keys.rs`), not through the `neno config check` binary.
- P01, deviation: the Session test runs at Seam 2 against `neno-server bridge` started on this computer (M21's harness, `tests/connection.rs`), not a container Host; the program is `dd | od` in raw mode, and Ctrl+Shift+T arrives as `CSI 116;6u` (libghostty-vt's legacy encoding of Ctrl+Shift+letter).
- P01: Seam 2 covers `AppConfig` and `Connection::configure`; `Client`'s reload on wake runs only on a display, so the display test (`tests/display.rs`, passed here on WSLg with Wayland and with X11) now saves a mistake into the real binary's config file and waits for it to be reported, and the idle check still sees 0 CPU ticks with the watcher running. The changed window title itself was seen only in Seam 2's headless surface.
- P01, merged with M22: `Connection::configure` also applies the config file's `[font]` (`Connection::set_font`), so a saved font change now reaches open windows (M22's deviation); `Client` takes the new `Look` for windows opened later. Test: `a_saved_font_applies_to_an_open_window` (Seam 2).
- Resolved: merged into integration/all-specs in 2f56ede (branch ticket/P01); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
- Validation (564e0fc, fddeaa5): `config_cli::config_check_suggests_the_new_id_for_an_old_one` goes through `neno config check`; vacuous until a built-in command has an alias.
- Validation fixes (50728dc, 12f219c): a `[keys]` ID with more dots than a split mask has bits crashed debug builds (fuzz `config`); paths split only at the first 8 dots, with `fuzz/regressions/config/keys-id-with-more-dots-than-a-mask-has-bits`.
- After validation, at the user's request: the Update command's ID is `release.update`, not `server.update` (the glossary avoids "Server" for anything but the `neno-server` program). Renamed before the first release, so no alias is kept.
