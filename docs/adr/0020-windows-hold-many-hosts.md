# A Window holds Tabs of many Hosts

Supersedes ADR 0003.

ADR 0003 gave each Host exactly one window. With a Local Host that neno opens on, and several remote Hosts in daily use, that meant juggling a window per Host, and a host picker that opened yet another window. A Window now holds Tabs of any Hosts, each Host's Tabs kept together in the Tab row under the Host's name and connection state, and there may be several Windows. Each Host still has one Connection, shared by its Tabs in every Window. A Window takes the Theme of the Host whose Tab it shows.

## Considered Options

- **Switching a window's Host in place.** This keeps one Host per window, but loses the window's Tabs whenever it switches.
- **A sidebar of Hosts with their Tabs.** ADR 0003 dropped it as the main UI schedule risk, and grouping in the Tab row gives the same overview.
- **Exactly one neno window.** This is simpler, but takes away arranging work by project.

## Consequences

- **The glossary:** **Connection** is no longer a window. **Window** is a term of its own.
- **Keys:** Ctrl+Shift+N, the usual new-window key, opens a Window. The host picker (`host.choose`) moves to Ctrl+Shift+H, opens inside the current Window, and adds a Tab there.
- **The Workspace file:** it records Windows with Tabs of any Hosts. Old files are read as one Window per old window.
- **Recipes:** a Recipe opens one Window.
- **Moving Tabs:** Tabs may later move between Windows; not yet.
