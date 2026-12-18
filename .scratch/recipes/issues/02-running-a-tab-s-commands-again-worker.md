# 02: Running a Tab's commands again (worker)

**Spec:** `.scratch/recipes/spec.md`

**What to build:** An existing Session can be asked to run commands again, which is how a Recipe's dev servers are restarted after a reboot. Recovery itself never reruns them.

**Blocked by:** 01 (The worker runs a Tab's commands at the prompt), neno-mvp 05 (Control: the latest attach takes it, others are read-only), neno-mvp 09 (Reboot recovery)

**Status:** resolved

- [x] A run-commands request for an existing Session runs the given commands under the same rules as ticket 01.
- [x] Only the client holding Control can make the request. Others are refused with a structured error.
- [x] A request while a run is still in progress is refused.
- [x] Recovering a Session never starts the runner, and the Recipe and Tab link in its metadata survives Recovery.
- [x] Tested: after a simulated reboot, Recovery types nothing, and a run-again request types the commands.

## Comments

- Protocol (band 140–149): body `RunCommands` = 141 (`repeated string commands = 1; uint64 control_token = 50`) on the worker connection (terminal channel; the bridge pipes it), reply `CommandsRunning` = 142; ErrorCodes `RunInProgress` = 140 and `NoRecipe` = 141. Client core: `AttachedSession::run_commands(Vec<String>)`, answered by `SessionEvent::CommandsRunning` or `SessionEvent::Refused`.
- Refusals: `NotInControl` (not the holder, or a stale token), `RunInProgress` (the runner still exists: a long-running last command such as a dev server counts as in progress until it returns), `InvalidArgument` (no commands, or commands failing the creation checks), and `NoRecipe`, added beyond the ticket: a Session no Recipe created has nothing to run again, and the spec puts running commands in other Sessions out of scope.
- Where the run starts: at once (line-editor check, then type) if the shell has reported a prompt, is the terminal's foreground group, and has no other process in that group (a command substitution such as `$(head)` stays in the shell's group, so `tcgetpgrp` alone isn't enough); otherwise at the next prompt report, with the 30 s timeout counted from the request and the usual banner if it passes. A builtin that reads with readline (`read -e`) while the shell is otherwise idle isn't detected beyond the `ICANON` check.
- Shells without an integration get the commands listed in a banner, as at creation. The request carries no starting directory: commands run in the shell's current directory (a Recovered shell's last one).
- Recovery never starts the runner (`recover_worker` passes no commands, unchanged from R01); tested with a simulated reboot in `crates/neno-server/tests/recipe_commands.rs` (Recovery types nothing; a run-again types every command in order, a second request while the last one runs is refused; the Recipe link stays in `session.json` and the commands don't).
- Also verified on container Hosts over SSH: `recipe_commands_on_{almalinux_9,centos_7,ubuntu_24_04}` end with a run-again in a zsh Session (zsh 5.0, 5.8, 5.9); the other three distros weren't run for this ticket.
- Resolved: merged into integration/all-specs in 32553cf (branch ticket/R02); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
