# 03: The palette finds Tabs, Sessions and Hosts

**Spec:** `.scratch/command-palette/spec.md`

**What to build:** The same box that runs commands also jumps to open Tabs, re-attaches this Host's detached and Interrupted Sessions, and opens other Hosts, so getting anywhere is a few keystrokes.

**Blocked by:** 02 (The command palette), neno-mvp 26 (One window per Host, and the host picker)

**Status:** resolved

- [x] Results are grouped by kind, in this order: commands, Tabs, Sessions, Hosts.
- [x] Choosing a Tab switches to it.
- [x] Choosing a detached Session attaches it in a new Tab. Choosing an Interrupted Session Recovers it on attach.
- [x] Choosing another Host opens or focuses its window.
- [x] Tabs match on name or terminal title, Sessions on name, and Hosts on name or alias.

## Comments

- Built in `crates/neno/src/app/connection/palette.rs`; Seam 2 tests in `crates/neno/tests/palette.rs` (Tabs, Sessions, grouping, golden `palette_tabs_sessions_hosts`) and `crates/neno/tests/windows.rs` (Hosts open or come forward).
- The Tab shown is not offered (choosing it would do nothing). A named Tab shows its terminal title beside it; only letters of the shown title are marked.
- Hosts offered: the config file's, then ssh_config aliases it doesn't name, then other Hosts with a window; the window's own Host is left out. "Alias" is read as the Host's `address` (an ssh_config alias or address).
- A Session list that fails just leaves the Sessions group out (logged to stderr); no row says so.
- Recent keys: Tab and Session `"<host>/<session id>"`, Host its name.
- Resolved: merged into integration/all-specs in 3de84c6 (branch ticket/P03); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
