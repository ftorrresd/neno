# 02: Running a Tab's commands again (worker)

**Spec:** `.scratch/recipes/spec.md`

**What to build:** An existing Session can be asked to run commands again, which is how a Recipe's dev servers are restarted after a reboot. Recovery itself never reruns them.

**Blocked by:** 01 (The worker runs a Tab's commands at the prompt), neno-mvp 05 (Control: the latest attach takes it, others are read-only), neno-mvp 09 (Reboot recovery)

**Status:** ready-for-agent

- [ ] A run-commands request for an existing Session runs the given commands under the same rules as ticket 01.
- [ ] Only the client holding Control can make the request. Others are refused with a structured error.
- [ ] A request while a run is still in progress is refused.
- [ ] Recovering a Session never starts the runner, and the Recipe and Tab link in its metadata survives Recovery.
- [ ] Tested: after a simulated reboot, Recovery types nothing, and a run-again request types the commands.
