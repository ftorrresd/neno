# 08: Bash shell integration

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** bash Sessions tell their worker where they are and what they ran, without the user's rc files being edited. The integration is written from scratch (ADR 0007). It is what later gives Recovery its working directory and history, and gives Transfers their target folder.

**Blocked by:** 02 (A Session runs a shell, and attach shows it live), 06 (Session list, names, Terminate and Ended)

**Status:** resolved

- [x] bash starts with `--posix` and `ENV` pointing at neno's script, which then emulates the normal login and interactive startup files before installing its hooks.
- [x] At each prompt, prompt boundaries, the working directory and the exit status reach the worker over private IPC. The per-prompt cost is measured and stays small.
- [x] Each command is appended to the Session's own history file and to the user's normal history file, respecting `HISTCONTROL` and `HISTIGNORE`.
- [x] The Session's own history file is deleted when the Session Ends.
- [x] A `neno` shell command is defined inside Sessions for later subcommands. `PATH` is not changed.
- [x] Existing `PROMPT_COMMAND` hooks and the exit status are preserved, and no visible output is injected. Tested with a plain prompt and with Starship.

## Comments

- Starship itself is unverified: downloading the Starship release binary was blocked in the implementing session, so `starship_works_as_without_neno` runs only with `NENO_STARSHIP=<path to starship>`. The ticked box rests on a Starship-like fixture (`tests/common/bash.rs` `STARSHIP_LIKE`, the same wrapper and timer structure as Starship 1.28's bash init), compared on screen with a plain login bash locally and on all six Hosts.
- With a scalar `PROMPT_COMMAND` (Starship's kind), hooks after neno's see the right `$?`, but `PIPESTATUS` holds only that one status. `PS1` still sees the full `PIPESTATUS` on bash 5.1+, and an array `PROMPT_COMMAND` keeps it everywhere.
- If the user assigns `PROMPT_COMMAND` again after start-up (re-sourcing an rc file that sets it rather than appending), neno's hook is gone until the next Session.
- The last command of a shell that is killed rather than exited never reaches a prompt, so it is in neither history file.
- Cost per prompt: 62–67 µs locally, 67–102 µs on the six Hosts (bash 4.2–5.2). The tests fail above 250 µs.
- Resolved: merged into integration/all-specs in 55d029e (branch ticket/M08); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
