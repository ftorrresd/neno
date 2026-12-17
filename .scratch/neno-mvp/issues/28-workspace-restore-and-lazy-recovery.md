# 28: Workspace restore and lazy recovery

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** When neno starts, it reopens the Host windows and Tabs that were open, and each Tab reattaches to its Session. Interrupted Sessions are Recovered only when something attaches them, so a reboot doesn't flood the Host with shells nobody is looking at.

**Blocked by:** 09 (Reboot recovery), 26 (One window per Host, and the host picker)

**Status:** ready-for-agent

- [ ] The Workspace (open Host windows and the Sessions their Tabs show) is saved and restored at launch.
- [ ] Restored Tabs attach immediately. An Interrupted Session in a restored Tab Recovers on that attach and shows its banner.
- [ ] Interrupted Sessions that aren't in a Tab stay Interrupted until attached from the new-tab menu.
- [ ] A Tab whose Session Ended while neno was closed is not restored.
