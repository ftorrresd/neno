# 05: The Theme follows the visible Tab

**What to build:** A Window draws everything (terminal, Tab row, title bar, dialogs, palette) in the Theme of the Host whose Tab it shows, and repaints it all when a Tab of a Host with another Theme becomes visible.

**Blocked by:** 02 (Tracer: one Window, two Hosts)

**Status:** ready-for-agent

- [ ] Golden images of one Window in two Hosts' Themes.
- [ ] A test switches Tabs and checks the whole frame repaints.
