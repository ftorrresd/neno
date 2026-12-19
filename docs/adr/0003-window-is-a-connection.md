# One window per Host, with tabs and no splits

Superseded by ADR 0020: a Window holds Tabs of many Hosts.

The original design let one window mix sessions from several hosts, with a sidebar listing servers and split panes inside tabs. We chose a narrower model: each Host gets exactly one window, its Connection. That window holds many tabs, and each tab shows one Session of that Host. There are no split panes, and no second window to the same Host.

## Consequences

- Requirement FR-009 ("Tabs and split panes") becomes "Tabs".
- The multi-host server sidebar and the split layout tree leave the UI. Native UI work was the project's main schedule risk, so this shrinks it.
- Opening a Host that already has a window focuses that window. `neno --connect <host>` does the same.
- Two sessions of the same Host cannot be seen side by side.
- Tabs never move between windows, because no other window can hold that Host's Sessions.
