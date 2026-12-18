# 28: Workspace restore and lazy recovery

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** When neno starts, it reopens the Host windows and Tabs that were open, and each Tab reattaches to its Session. Interrupted Sessions are Recovered only when something attaches them, so a reboot doesn't flood the Host with shells nobody is looking at.

**Blocked by:** 09 (Reboot recovery), 26 (One window per Host, and the host picker)

**Status:** resolved

- [x] The Workspace (open Host windows and the Sessions their Tabs show) is saved and restored at launch.
- [x] Restored Tabs attach immediately. An Interrupted Session in a restored Tab Recovers on that attach and shows its banner.
- [x] Interrupted Sessions that aren't in a Tab stay Interrupted until attached from the new-tab menu.
- [x] A Tab whose Session Ended while neno was closed is not restored.

## Comments

- Tested at Seam 2 (`crates/neno/tests/workspace.rs`, headless windows against local bridges); not tried on a real display or over SSH. The Interrupted Sessions are made by killing their workers (`LocalHost::interrupt`), not by a simulated reboot, so the banner says neno-server stopped rather than that the machine restarted.
- "Stay Interrupted until attached from the new-tab menu": the test checks they stay Interrupted after a restore; attaching one from the menu is M25's test in `tests/tabs.rs`.
- Closing the last Host window (which quits neno) keeps it in the Workspace, unless its last Tab was closed; closing any other window takes it out. A window whose Sessions all Ended starts a new Session.
- `HostSessions::logout_report` (M37) isn't shown in the GUI yet: no ticket criterion here asks for it.
- Resolved: merged into integration/all-specs in 9cccabd (branch ticket/M28); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
- Fix pass e6814d4 (merged in 11c5e9e): "Quit neno" (`app.quit`, Ctrl+Shift+Q) keeps every window in the Workspace; `quitting_neno_keeps_every_window_in_the_workspace`.
