# 01: Tracer: neno opens on the Local Host

**What to build:** With nothing to restore, neno opens a window with a new Session on the Local Host, reached through local `neno-server` processes from the embedded server installed on this computer. The Local Host is first in the host picker and `neno --connect local` works. Its new Sessions use this Client's Release without an Update question.

**Blocked by:** system-ssh 01 (Prefactor: one seam for reaching a Host)

**Status:** ready-for-agent

- [ ] The embedded server is installed into the per-user releases directory with the usual lock, staging, check and rename; development builds use `NENO_SERVER_BIN`.
- [ ] The Local Host connects without SSH and is shown as the computer's hostname marked "local".
- [ ] Local Sessions survive closing their Tab and quitting neno, and the Workspace restores them.
- [ ] A headless window test: an empty Workspace starts on a Local Host window.
- [ ] There is never an Update question for the Local Host.
- [ ] AGENTS.md and the `neno-mvp` spec's out-of-scope line are updated; ADR 0019 holds.
