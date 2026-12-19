# This computer is a Host, reached without SSH

The MVP left local Sessions out. neno is now the user's everyday terminal, and it opens on this computer when there's nothing to restore. Rather than give the Client local shells of its own, we made this computer's own account a Host, the **Local Host**. neno installs its embedded `neno-server` here as on any Host, and runs its bridges as child processes instead of over SSH. Local Sessions are real Sessions: they outlive Tabs and the Client, they Recover after a reboot, and Alerts, the Workspace and Recipes work as on any Host.

## Considered Options

- **A plain local PTY owned by the Client.** It is simpler, but dies with its Tab or with neno, and has none of a Session's guarantees. Users would have two kinds of terminal that behave differently.
- **`ssh localhost`.** This needs an sshd running on the desktop, and a login.

## Consequences

- **Its environment:** Local Host Sessions inherit the creating neno's environment (display, D-Bus, agent, PATH) instead of the scrubbed environment remote Sessions get. A Session Recovered after a reboot gets the Recovering neno's environment, so nothing of the old one is restored (ADR 0011 still holds).
  - **What travels:** the Client sends its environment without `TERM`, `COLORTERM` and `NENO_*`, at most 256 KiB, in new fields of the create, attach and Move requests. A Move restarts the shell, so it carries the environment too. Only a bridge the Local Host's Client started (it sets `NENO_LOCAL_HOST`) uses it; any other ignores it, so remote Sessions keep the environment sshd gives them. The worker gets it on its stdin, like a Recipe's commands, and it is never stored.
  - **Every attach carries it.** The Client can't know whether a Session's worker still runs when it attaches: a Session listed as running may have been Interrupted since, and a Recovery without the desktop's environment is exactly what user story 9 rules out. The cost is a few KiB over a local pipe on each attach (256 KiB at most), which a running worker ignores; remote attaches carry nothing.
  - **Which variables win:** neno's own (`TERM`, `COLORTERM`, `NENO_*`) and who the user is (`HOME`, `USER`, `LOGNAME`, `SHELL`) are the worker's. `PWD`, `OLDPWD`, `SHLVL` and `_` describe neno's own process and are dropped; the shell sets its own. The Client's `PATH` and `LANG` replace the scrubbed defaults, and everything else of the Client's is kept. The shell integration's variables, and a Recovered shell's `PWD`, win over all of it.
  - **The login files keep it:** user story 8 names `PATH`, so the Client's `PATH` survives the system profile: bash's integration puts it back after `/etc/profile` (Debian's assigns `PATH` outright) and before the user's own login files, which add to it as they would in a desktop terminal. zsh's system files keep an inherited `PATH` (Debian's `/etc/zsh/zshenv` sets one only when there is none; others add to it), so zsh needs nothing. Variables the integration takes the place of come back too: bash's `ENV` and zsh's `ZDOTDIR`, passed as `NENO_ENV` and `NENO_ZDOTDIR`.
  - **Older Releases:** a bridge of a Release before this one ignores the environment, so a local Session that such a bridge Recovers gets the scrubbed environment. That happens only when that older Release is the newest installed, since Interrupted Sessions are Recovered by the newest Release's bridge.
- **Updates:** the Local Host never asks before an Update. New Sessions use the Client's Release at once.
- **Its name:** `local` is a reserved Host name in the config, Recipes and `neno --connect`.
- **Shared Sessions:** if this computer is also reached as a remote Host over SSH with the same account, both show the same Sessions.
