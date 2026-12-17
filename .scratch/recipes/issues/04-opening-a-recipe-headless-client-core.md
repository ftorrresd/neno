# 04: Opening a Recipe (headless client core)

**Spec:** `.scratch/recipes/spec.md`

**What to build:** The client core can open a Recipe across Hosts. It reuses the Sessions the Recipe created before, Recovers Interrupted ones, and creates only what's missing, without ever duplicating a Session, even when two computers open the same Recipe at once.

**Blocked by:** 01 (The worker runs a Tab's commands at the prompt), 03 (Recipes in the config file, and the configuration skill), neno-mvp 15 (Attach to a Session through the bridge (headless)), neno-mvp 16 (Reconnect after a dropped network)

**Status:** ready-for-agent

- [ ] The client core API opens a named Recipe, given whether its commands may run, and groups its Tabs by Host.
- [ ] For each Tab, a Session whose metadata records this Recipe and Tab is reused: attached, or Recovered if Interrupted. Otherwise a Session is created with the Tab's Session name, starting directory, commands (only when allowed) and the Recipe and Tab names.
- [ ] Matching uses the recorded Recipe and Tab names, never the Session name.
- [ ] Creation takes a lock on the Host for that Recipe and Tab, and checks again for a match while holding it. If an earlier race left more than one match, the most recently attached Session is used.
- [ ] The result gives each Host's Tabs in Recipe order, and which Tab to focus: the marked one, or the first.
- [ ] An unreachable Host's part waits until it connects and can be cancelled, while the other Hosts proceed.
- [ ] Tested at the client-core seam: reopening runs nothing in reused Sessions, a renamed Session is still reused, and two Clients opening at once create one Session per Tab.
