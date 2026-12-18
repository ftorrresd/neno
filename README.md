# neno

A Linux desktop terminal whose shells live on remote Hosts.

You add a Host, and neno connects over SSH with its own built-in client. On first connect it installs its own unprivileged `neno-server` into your home directory, with no root, no package manager and no internet access needed on the Host. Every shell is a **Session** that keeps running on the Host when you close a Tab, quit neno, lose the network or switch computers. neno reconnects by itself and brings the screen back as it was.

- **One window per Host**, with as many Tabs as you like. neno restores your windows and Tabs when it starts.
- **Reboots are survivable.** After the Host restarts, attaching a Session Recovers it: a fresh shell in the same directory, with the old screen, scrollback and command history. Nothing is run again.
- **Files go where your coding agent can read them.** Drop a file or paste a screenshot into a Tab, and neno copies it to the Host and types its path. Shift+drop and `neno get` move files either way.
- **Alerts** tell you when a program in a background Tab or a detached Session needs you.
- **Recipes** open a set of named Tabs and type their commands, after you approve them.
- **Themes**, a **command palette** (Ctrl+Shift+P) and rebindable keys.
- **Updates are safe.** A newer neno works with the older `neno-server` already on a Host and asks before Updating it. Running Sessions are never disturbed.
- **Configuration is one TOML file**, and neno ships a skill so a coding agent can edit it for you (`neno skill install`).

## Licence

MIT or Apache-2.0, at your option (`LICENSE-MIT`, `LICENSE-APACHE`). Third-party notices are in `licenses/`, and `neno licenses` prints them.
