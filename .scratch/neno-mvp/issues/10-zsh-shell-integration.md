# 10: Zsh shell integration

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** zsh Sessions get the same integration as bash: prompt boundaries, working directory, exit status and history reach the worker, without the user's rc files being edited.

**Blocked by:** 08 (Bash shell integration)

**Status:** ready-for-agent

- [ ] zsh starts with a temporary `ZDOTDIR` that hands off to the user's real `ZDOTDIR` and startup files.
- [ ] Prompt boundaries, working directory and exit status are reported as for bash.
- [ ] History goes to the Session's own file and the user's normal history file, respecting the user's zsh history options.
- [ ] Recovery works for zsh Sessions.
- [ ] Tested with a plain zsh, oh-my-zsh and Powerlevel10k where they can be installed in the container image.
