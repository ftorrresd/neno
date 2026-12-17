# 03: The palette finds Tabs, Sessions and Hosts

**Spec:** `.scratch/command-palette/spec.md`

**What to build:** The same box that runs commands also jumps to open Tabs, re-attaches this Host's detached and Interrupted Sessions, and opens other Hosts, so getting anywhere is a few keystrokes.

**Blocked by:** 02 (The command palette), neno-mvp 26 (One window per Host, and the host picker)

**Status:** ready-for-agent

- [ ] Results are grouped by kind, in this order: commands, Tabs, Sessions, Hosts.
- [ ] Choosing a Tab switches to it.
- [ ] Choosing a detached Session attaches it in a new Tab. Choosing an Interrupted Session Recovers it on attach.
- [ ] Choosing another Host opens or focuses its window.
- [ ] Tabs match on name or terminal title, Sessions on name, and Hosts on name or alias.
