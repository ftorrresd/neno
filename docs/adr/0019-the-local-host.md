# This computer is a Host, reached without SSH

The MVP left local Sessions out. neno is now the user's everyday terminal, and it opens on this computer when there's nothing to restore. Rather than give the Client local shells of its own, we made this computer's own account a Host, the **Local Host**. neno installs its embedded `neno-server` here as on any Host, and runs its bridges as child processes instead of over SSH. Local Sessions are real Sessions: they outlive Tabs and the Client, they Recover after a reboot, and Alerts, the Workspace and Recipes work as on any Host.

## Considered Options

- **A plain local PTY owned by the Client.** It is simpler, but dies with its Tab or with neno, and has none of a Session's guarantees. Users would have two kinds of terminal that behave differently.
- **`ssh localhost`.** This needs an sshd running on the desktop, and a login.

## Consequences

- **Its environment:** Local Host Sessions inherit the creating neno's environment (display, D-Bus, agent, PATH) instead of the scrubbed environment remote Sessions get. A Session Recovered after a reboot gets the Recovering neno's environment, so nothing of the old one is restored (ADR 0011 still holds).
- **Updates:** the Local Host never asks before an Update. New Sessions use the Client's Release at once.
- **Its name:** `local` is a reserved Host name in the config, Recipes and `neno --connect`.
- **Shared Sessions:** if this computer is also reached as a remote Host over SSH with the same account, both show the same Sessions.
