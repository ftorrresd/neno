# 30: Update, Move and recovery in the GUI

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The Update decisions from the client core become prompts and commands, so upgrading neno never strands Sessions and the user stays in control of when a Host changes.

**Blocked by:** 17 (Update neno-server while Sessions keep their Release), 18 (Move, and Recovery onto the newest Release), 25 (Title bar and Tabs), command-palette 02 (The command palette)

**Status:** resolved

- [x] Connecting to a Host with an older Release shows the Update prompt once per Host per Client release, with 'don't ask again for this Host'.
- [x] An 'Update neno-server' command is in the command palette.
- [x] A Host below the Client's floor shows 'Update required', with its older Sessions listed but not attachable.
- [x] A Session on an older Release offers 'Move to <release>', with a confirmation that its programs will end.
- [x] An older Client labels newer Sessions 'needs neno X or newer'.

## Comments

- Tested headless (Seam 2) over SSH against container Hosts: `crates/neno/tests/releases_hosts.rs` (AlmaLinux 9, Ubuntu 24.04; in `COMPAT_TESTS`, so `cargo xtask ci compat` runs it) and locally `crates/neno/tests/releases.rs`. Not seen on a real display.
- "Don't ask again for this Host" is a third dialog button (the widget kit has no checkbox). Escape or "Not now" declines for this Client release. New Sessions wait for the answer, so the first one lands on the Release the user chose.
- "Update required": the Host can't be listed before the Update (no bridge of a supported Release), so the older Sessions are listed in the new-tab menu after it, disabled ("too old for this neno"), each followed by its "Move to neno-server X" row. The dialog says so.
- The palette's Move title is the registry's "Move to <release ID>"; the menu row and the confirmation use `MoveOffer::action()` ("Move to neno-server X"). A Move from a Tab detaches it, Moves, and attaches it again in the same Tab (the app attaches through `HostSessions`, not a client-core `Connection`, so it doesn't relink by itself). A failed Move shows a banner and reattaches the Session where it runs.
- Also shows `HostSessions::logout_report()` on connect (M37's GUI part): a Warning banner with a Details dialog.
- Recovery itself is the server's; nothing in the GUI reruns commands.
- The client-core container test `moves_a_session_onto_the_newer_release_on_almalinux_9` failed once under load here and passed 3 times after; cause not found.

- A window opened for a Recipe (R05) starts its Tabs at once, without the Update prompt (they land on the Host's current Release); the "Update neno-server" command still works there.
- The Update/Move/lost-Sessions dialogs are `WindowDialog::Release` (M31's enum). A restored window (M28) asks about the Update before its Tabs come back.
- Resolved: merged into integration/all-specs in 62a81e6 (branch ticket/M30); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
