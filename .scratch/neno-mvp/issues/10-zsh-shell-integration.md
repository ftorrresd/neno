# 10: Zsh shell integration

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** zsh Sessions get the same integration as bash: prompt boundaries, working directory, exit status and history reach the worker, without the user's rc files being edited.

**Blocked by:** 08 (Bash shell integration)

**Status:** resolved

- [x] zsh starts with a temporary `ZDOTDIR` that hands off to the user's real `ZDOTDIR` and startup files.
- [x] Prompt boundaries, working directory and exit status are reported as for bash.
- [x] History goes to the Session's own file and the user's normal history file, respecting the user's zsh history options.
- [x] Recovery works for zsh Sessions.
- [x] Tested with a plain zsh, oh-my-zsh and Powerlevel10k where they can be installed in the container image.

## Comments

- Recovery is tested locally (a simulated reboot, then the debug attach Recovers the Session): the banner says the command history is back, the fresh zsh has the Session's history (`fc -R` at its first prompt, after zsh read `HISTFILE`), nothing goes to either history file twice, and it starts in the directory zsh last reported. There is no zsh Recovery test on the container Hosts.
- Powerlevel10k is not tested on CentOS 7: its zsh is 5.0.2 and Powerlevel10k needs 5.1. oh-my-zsh and a plain zsh are tested on all six Hosts. Both frameworks are pinned (oh-my-zsh 00c1411, Powerlevel10k v1.20.0) and fetched with checksums when the images are built; Powerlevel10k runs with gitstatus off, as the Hosts have no internet.
- `ADD --checksum` in the Containerfiles works with podman 5.8 here; the CI runner's older podman is unverified.
- Known differences from a plain login zsh: inside the user's `.zshenv`, `$0` is that file's path rather than `-zsh` (neno sources it; Ghostty and kitty do the same); `/etc/zshenv` sees neno's `ZDOTDIR` (one that sets `ZDOTDIR` itself bypasses the integration); zsh's new-user wizard never runs; `zsh/parameter` and the `zstat` builtin (only that, so no `stat` builtin) get loaded.
- If the user's files assign `precmd_functions`, `preexec_functions` or `zshaddhistory_functions` rather than adding to them (oh-my-zsh and Powerlevel10k add), or the user runs `exec zsh`, neno's hooks are gone until the next Session.
- History: when zsh writes `HISTFILE` only on exit (or not at all), neno's hook hands the new commands over through zsh's own writer (`fc -AI`), so the user's history options apply and zsh's exit save writes nothing twice. With share_history or inc_append_history the worker copies the bytes zsh wrote for this shell's command; with inc_append_history_time it takes the last entry zsh wrote during the command, which is another shell's if this command wasn't saved and another shell wrote meanwhile. The Session keeps its own history even when the user's zsh keeps none (no `HISTFILE`, or `SAVEHIST=0`), as for bash.
- A subshell such as `(exit 3)` makes zsh itself save history again on its exit; that duplicate is zsh's own, with or without neno.
- Cost per prompt (zshaddhistory + preexec + precmd hooks, fastest of three runs of 1000): 115–190 µs locally on a quiet machine. The tests compare it with a fork (`$(:)`) timed in turns in the same shell, because the machine was shared with other agents (load up to 21) and wall-clock times doubled: the hooks took 0.35–0.7 of a fork everywhere (167–366 µs against 459–677 µs on the six Hosts with all their tests at once). They fail if the hooks cost as much as a fork. bash's tests keep their 250 µs bound.
- Resolved: merged into integration/all-specs in 2509cc2 (branch ticket/M10); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
