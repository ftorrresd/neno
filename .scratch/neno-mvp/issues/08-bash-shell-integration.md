# 08: Bash shell integration

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** bash Sessions tell their worker where they are and what they ran, without the user's rc files being edited. The integration is written from scratch (ADR 0007). It is what later gives Recovery its working directory and history, and gives Transfers their target folder.

**Blocked by:** 02 (A Session runs a shell, and attach shows it live), 06 (Session list, names, Terminate and Ended)

**Status:** ready-for-agent

- [ ] bash starts with `--posix` and `ENV` pointing at neno's script, which then emulates the normal login and interactive startup files before installing its hooks.
- [ ] At each prompt, prompt boundaries, the working directory and the exit status reach the worker over private IPC. The per-prompt cost is measured and stays small.
- [ ] Each command is appended to the Session's own history file and to the user's normal history file, respecting `HISTCONTROL` and `HISTIGNORE`.
- [ ] The Session's own history file is deleted when the Session Ends.
- [ ] A `neno` shell command is defined inside Sessions for later subcommands. `PATH` is not changed.
- [ ] Existing `PROMPT_COMMAND` hooks and the exit status are preserved, and no visible output is injected. Tested with a plain prompt and with Starship.
