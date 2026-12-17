# 26: One window per Host, and the host picker

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** One neno process holds every window, and each Host has exactly one window. The host picker opens Hosts and adds new ones.

**Blocked by:** 19 (Config file and Workspace state), 25 (Title bar and Tabs)

**Status:** ready-for-agent

- [ ] `neno --connect <host>` and `neno --new-window` reach the running instance instead of starting a second process.
- [ ] Each Host has at most one window. Opening a Host that is already open focuses its window.
- [ ] The host picker (Ctrl+Shift+N) lists configured Hosts and ssh_config aliases, and appears at startup when there's nothing to restore.
- [ ] The 'Add host' form (address, port, user, authentication method) writes the Host into the config file, keeping its comments and formatting.
- [ ] Two Host windows share one process, and a second window never costs a second login to the same Host.
