# Windows that hold many Hosts

Status: ready-for-agent

The third of four specs, after `system-ssh` and `local-host`, before `edit-config`. It uses the vocabulary in GLOSSARY.md (Window, Connection, Tab, Local Host, Attach and Theme as redefined in this design session) and follows ADR 0020, which replaces ADR 0003.

## Problem Statement

Each Host gets a window of its own. With a local shell, lxplus and aite2 open, I juggle three windows, and switching between my own Tabs means switching windows. The host picker opens yet another window, which isn't what I meant when I asked for a Host: I wanted it here, in the window I'm working in. And I can't get rid of Sessions I've forgotten on a Host without attaching each one first.

## Solution

A Window holds Tabs of any Hosts, each Host's Tabs kept together under the Host's name and connection state. I can open as many Windows as I like.

- **Opening Tabs and Windows:**
  - **Ctrl+Shift+T:** a new Tab on the current Tab's Host.
  - **Ctrl+Shift+H:** another Host chosen in this Window. Choosing it offers that Host's detached Sessions to Attach, or a new Session.
  - **Ctrl+Shift+N:** a new Window on the Local Host.
- **The Theme follows the visible Tab:** a Window takes the Theme of the Host whose Tab it shows.
- **Terminating from the Host's menu:** a single Session there can be Terminated without attaching it, and so can all of the Host's detached Sessions at once.

## User Stories

1. As a user, I want one Window to hold Tabs of several Hosts, so that my local shell, lxplus and aite2 sit side by side.
2. As a user, I want each Host's Tabs kept together in the Tab row, under the Host's name, so that I see at a glance which Tab runs where.
3. As a user, I want each Host's group to show its connection state (connecting, logging in, installing, reconnecting, needs login, failed), so that I know which Host is in trouble.
4. As a user, I want a Host group with an Alert in any of its Tabs marked, so that I notice it when the group is crowded.
5. As a user, I want to open as many Windows as I like, each with any mix of Hosts, so that I can arrange work by project rather than by Host.
6. As a user, I want Ctrl+Shift+T to open a new Tab on a new Session of the current Tab's Host, so that adding a shell where I am is one key.
7. As a user, I want Ctrl+Shift+H to open the host picker inside the current Window, so that choosing a Host never opens another window.
8. As a user, I want the Local Host listed first in the picker, so that a local Tab is always one choice away.
9. As a user, I want choosing a Host to show its menu: "New Session" first, then its detached Sessions with their Alerts, so that I decide between new work and coming back to old work.
10. As a user, I want choosing a Host with no detached Sessions to open a new Session at once, so that I'm not shown a menu with one choice.
11. As a user, I want each Host group's "+" to open the same menu, so that the mouse gets the same choice.
12. As a user, I want Sessions that another computer is showing listed in the menu as such, so that I know attaching one takes Control from it.
13. As a user, I want Ctrl+Shift+N to open a new Window on the Local Host, as other terminals' new-window key does, so that my hands already know it.
14. As a user, I want `neno --new-window` to do the same as Ctrl+Shift+N, so that launchers and scripts get a new Window.
15. As a user, I want `neno --connect HOST` to open a new Tab on a new Session of HOST in the Window I used last, or in a new Window when none is open, so that scripts add Tabs where I'm working.
16. As a user, I want a Window to take the Theme of the Host whose Tab it shows (terminal, Tab row, title bar, dialogs and palette), so that the whole Window tells me where I am.
17. As a user, I want switching to a Tab of a Host with another Theme to recolour the whole Window at once, so that production never looks like my local shell.
18. As a user, I want one Connection per Host however many Windows show its Tabs, so that a Host logs in once.
19. As a user, I want a Host's Connection closed once no Window shows any of its Tabs, so that idle Hosts don't hold a login open.
20. As a user, I want a Host's group to disappear from a Window when I close its last Tab there, so that the Tab row only shows what I use.
21. As a user, I want login prompts and host-key questions to appear in the Window where I asked for the Host, so that I answer them where I'm looking.
22. As a user, I want to Terminate a Session listed in a Host's menu without attaching it, with Delete or its ×, so that forgotten Sessions don't pile up.
23. As a user, I want Terminating a detached Session to happen at once, so that cleaning up is quick.
24. As a user, I want Terminating an attached Session (my own Tab's, or one another computer shows) to ask first, naming it, so that I never kill work someone is looking at by accident.
25. As a user, I want "Terminate detached Sessions…" in a Host's menu and in the palette to end every Session of that Host that no computer is showing, so that I can clear a Host in one step.
26. As a user, I want a short notice saying how many Sessions were Terminated, so that I know it worked.
27. As a user, I want "Terminate session" on the current Tab to keep working from the palette, now always asking, so that I can end what I'm looking at.
28. As a user, I want a Recipe to open its Tabs together in one new Window, grouped by Host, so that a project opens as one place.
29. As a user, I want reopening a Recipe to bring forward Tabs that are already open instead of opening them twice, so that Recipes stay idempotent.
30. As a user, I want "Quit neno" to keep every Window in the Workspace and closing a Window by hand to take just it out, as today, so that my habits still hold.
31. As a user, I want neno to restore each Window with its Tabs of every Host, in order, so that my layout survives restarts.
32. As a user upgrading from a neno with one window per Host, I want each of my old windows restored as a Window with that Host's Tabs, so that nothing is lost.
33. As a user, I want Next/Previous Tab (Ctrl+PageDown/PageUp) to move across Host groups in Tab-row order, so that one key cycles through the whole Window.
34. As a user, I want the Window's title to name the visible Tab's Host and title, so that the taskbar tells Windows apart.
35. As a user, I want Control, read-only Tabs, Drops, Transfers and Alerts to behave per Tab exactly as before, so that mixing Hosts changes nothing inside a Tab.
36. As a user, I want my `[keys]` bindings for `host.choose` to keep working with the new meaning, so that my config needn't change.

## Implementation Decisions

- **Windows, Connections and Tabs come apart.** Today one window is one Host's Connection.
  - **Client:** the Client owns the Windows and one Connection per Host in use.
  - **Window:** a Window owns its Tabs, its `WindowUi` and its surface.
  - **Tab:** a Tab refers to its Host's Connection and its Session.
  - **Opening and closing:** a Host's Connection opens when the first Tab of that Host is created in any Window, and closes when its last Tab anywhere closes and no host menu for it is open.
  - **Within a Connection:** the client core's per-Host `Connection` and `HostSessions` are unchanged.
- **The Tab row** groups Tabs by Host in order of first appearance. Each group is headed by the Host's display name, its connection state and an Alert mark, with a "+" button. New Tabs join their Host's group. Tabs don't move between groups or Windows.
- **Commands (ADR 0016, IDs stable):**
  - `tab.new` (Ctrl+Shift+T): a new Session on the current Tab's Host, or on the Local Host when the Window has no Tab.
  - `host.choose` (Ctrl+Shift+H, moved from Ctrl+Shift+N): the host picker as an in-Window overlay, like the palette. Choosing a Host opens its menu.
  - `window.new` (new, Ctrl+Shift+N): a new Window with a new Tab on the Local Host.
  - `session.terminate`: always confirms now, because the current Tab's Session is attached.
  - `sessions.terminate_detached` (new): "Terminate detached Sessions…", with a Host value step in the palette.
- **The Host's menu** is today's new-tab menu, extended:
  - "New Session", then the Host's Sessions this Client doesn't show: detached ones, and ones another Client shows, marked as such.
  - Attaching one that another Client shows takes Control, as today.
  - Delete or × Terminates the selected Session: at once when it is detached, after a confirmation naming it when it is attached.
  - "Terminate detached Sessions…" ends every detached Session of the Host at once and shows a notice with the count.
  - When the Host has no Sessions to list, choosing it skips the menu and creates a new Session.
- **The host picker** stops being a window of its own: it opens inside the current Window. Its "Add host" form is kept.
- **Themes:** a Window draws everything in the Theme of the Host whose Tab is visible (the default Theme when there is none). Switching to a Tab of a Host with another Theme repaints the whole Window. The replicas' default colours follow their own Host's Theme, as today.
- **Command line:**
  - `neno --connect HOST` adds a Tab on a new Session of HOST to the Window that was focused last, or opens a new Window when none is open. It goes through the running instance, as today.
  - `neno --new-window` runs `window.new`.
- **Recipes:** `RecipeOpening` keeps finding or creating each Tab's Session per Host. The app places the Tabs in one new Window, in the Recipe's order and grouped by Host, and brings forward Tabs whose Sessions are already shown instead of attaching them twice.
- **The Workspace file** gets a new format: Windows, each holding its Tabs in order, each Tab with its Host and Session. A file in the old format (one window per Host) is read as one Window per old window. A file of a newer format still isn't read.
- **Prompts** (askpass dialogs, host keys) for a Host appear in the Window whose action started its Connection, or else in the Window focused last.
- **Docs:**
  - ADR 0020, marking ADR 0003 superseded;
  - the glossary (already updated);
  - AGENTS.md's description of the app;
  - the configuration skill's `[keys]` defaults;
  - the release checklist: a new item for several Windows and Themes on real desktops.

## Testing Decisions

- A good test drives the app as a user does (keys, pointer events, commands) and asserts what's on screen or in the Workspace: the Tab row's groups, which Session a Tab shows, which Window got a Tab, the Theme a frame is drawn in. It never asserts the app's internal structures.
- **Seam 2, `WindowUi` and golden images:**
  - the grouped Tab row with group headers, states and Alert marks;
  - the host picker and the Host's menu as overlays;
  - Terminate confirmations;
  - a Window drawn in the visible Host's Theme, and repainted on switching Tabs.
- **The app's headless windows** against local bridges and the Local Host, with the fake Desktop for several Windows:
  - Ctrl+Shift+T, H and N;
  - the menu attaching a detached Session, and skipping when there's none;
  - Terminate one detached Session (no question) and one attached elsewhere (confirmed);
  - "Terminate detached Sessions…" and its count;
  - a Host's Connection closed after its last Tab;
  - `--connect` into the Window focused last;
  - a Recipe opening one Window, and reopened without duplicates;
  - the Workspace restored, and an old-format file converted.
- **Prior art:** the app's Tab, palette, window and Recipe tests (`tests/windows.rs` fakes the Desktop), the golden images of the title bar and Tabs, and the client core's Workspace tests.
- **The live walkthrough's steps** are updated for the new keys and for Windows that mix Hosts.

## Out of Scope

- Moving or dragging Tabs between Windows or between groups (later).
- Split panes.
- A sidebar of Hosts.
- Terminating detached Sessions across every Host at once.

## Further Notes

- **What ships before this:** the Local Host (`local-host`) must land first, because Ctrl+Shift+N and an empty Window's Tab open on it.
- **Window title buttons** (minimise, maximise, close) and banners are unchanged. A Tab's banners (reconnecting, Interrupted, read-only) stay inside the Tab.
