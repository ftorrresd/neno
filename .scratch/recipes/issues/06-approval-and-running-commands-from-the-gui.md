# 06: Approval, and running commands from the GUI

**Spec:** `.scratch/recipes/spec.md`

**What to build:** Opening a Recipe can now run its commands, but only after the user has seen and approved them, and again whenever they change. Coding agents can edit the config file, so this is the guard against a silent edit (ADR 0017).

**Blocked by:** 05 (Opening Recipes from the GUI (Tabs only))

**Status:** ready-for-agent

- [ ] Before commands run, a dialog lists each Tab's Host, starting directory and commands, with 'Run', 'Open without running' and 'Cancel'.
- [ ] 'Run' opens the Recipe with its commands, 'Open without running' opens the Tabs without commands, and 'Cancel' opens nothing.
- [ ] An approval is stored in the Workspace state file, keyed by the Recipe name and a hash of every Tab's Host, starting directory and commands.
- [ ] Unchanged content never asks again on this computer. Any change to a command, Host or starting directory asks again.
- [ ] Reopening a Recipe that creates no new Sessions runs nothing and asks nothing.
- [ ] Tested at the GUI seam: golden images of the dialog, each choice's outcome, and asking again after a change.
