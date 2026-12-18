# 04: Opening a Recipe (headless client core)

**Spec:** `.scratch/recipes/spec.md`

**What to build:** The client core can open a Recipe across Hosts. It reuses the Sessions the Recipe created before, Recovers Interrupted ones, and creates only what's missing, without ever duplicating a Session, even when two computers open the same Recipe at once.

**Blocked by:** 01 (The worker runs a Tab's commands at the prompt), 03 (Recipes in the config file, and the configuration skill), neno-mvp 15 (Attach to a Session through the bridge (headless)), neno-mvp 16 (Reconnect after a dropped network)

**Status:** resolved

- [x] The client core API opens a named Recipe, given whether its commands may run, and groups its Tabs by Host.
- [x] For each Tab, a Session whose metadata records this Recipe and Tab is reused: attached, or Recovered if Interrupted. Otherwise a Session is created with the Tab's Session name, starting directory, commands (only when allowed) and the Recipe and Tab names.
- [x] Matching uses the recorded Recipe and Tab names, never the Session name.
- [x] Creation takes a lock on the Host for that Recipe and Tab, and checks again for a match while holding it. If an earlier race left more than one match, the most recently attached Session is used.
- [x] The result gives each Host's Tabs in Recipe order, and which Tab to focus: the marked one, or the first.
- [x] An unreachable Host's part waits until it connects and can be cancelled, while the other Hosts proceed.
- [x] Tested at the client-core seam: reopening runs nothing in reused Sessions, a renamed Session is still reused, and two Clients opening at once create one Session per Tab.

## Comments

- Resolved: merged into integration/all-specs in 5cbb954 (branch ticket/R04); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
- Ticked at close-out: every criterion is tested at the client-core seam (see the trace); the file was not updated when R04 merged.
