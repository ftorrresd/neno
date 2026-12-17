# 01: The worker runs a Tab's commands at the prompt

**Spec:** `.scratch/recipes/spec.md`

**What to build:** A Session can be created with a starting directory, a list of commands, and the Recipe and Tab names that created it. The worker types the commands into the new shell one at a time, each only when shell integration says the prompt is ready, and stops with an Alert event if one fails. The commands finish even if no Client is attached (ADR 0017). This works headless, through the debug attach command and test programs, so it can land with the server core.

**Blocked by:** neno-mvp 06 (Session list, names, Terminate and Ended), neno-mvp 10 (Zsh shell integration)

**Status:** ready-for-agent

- [ ] Creating a Session can carry a starting directory, a list of commands, and the Recipe and Tab names. The protocol carries them from the first `neno-server` Release.
- [ ] The new login shell starts directly in the starting directory. A missing directory falls back to the home directory, and the worker writes a warning onto the Session's screen, as with the recovery banner.
- [ ] The Recipe and Tab names are stored in the Session's metadata. The commands are not stored once they've run.
- [ ] The runner waits for the first prompt report, types a command followed by Enter, waits for the next prompt report and reads its exit status, then continues with the next command.
- [ ] A non-zero exit stops the remaining commands and raises an Alert event naming the command and its exit status, remembered while nothing is attached. If Alerts aren't built yet, this ticket adds that event.
- [ ] For shells other than bash and zsh, or when no prompt report arrives within 30 seconds, nothing is typed and the worker writes a banner listing the commands onto the Session's screen.
- [ ] The runner works the same with no Client attached, and stops if the Session Ends.
- [ ] Tested at the client-core seam with bash and zsh, a failing command, a long-running last command, an `sh` login shell, a broken prompt hook, a missing directory, and a run that completes while detached.
