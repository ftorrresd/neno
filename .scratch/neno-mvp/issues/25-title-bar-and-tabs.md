# 25: Title bar and Tabs

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** A Host's window has a proper title bar with Tabs in it, and many Tabs, each showing one Session. Closing a Tab Detaches. The new-tab menu brings back detached and Interrupted Sessions. This ticket also builds the basic widget kit that every later screen uses.

**Blocked by:** 06 (Session list, names, Terminate and Ended), 21 (A window shows a live Session), command-palette 01 (Command registry and key bindings)

**Status:** ready-for-agent

- [ ] The widget kit has a text field with IME, buttons, lists, modal dialogs and a progress view.
- [ ] On GNOME, neno draws its own title bar with the Tabs in it, with move, resize and window-menu behaviour. winit's built-in GNOME title bar (the `wayland-csd-adwaita` feature) is off.
- [ ] Ctrl+Shift+T opens a new Tab, Ctrl+Shift+W closes one (Detach), and Ctrl+PageUp/PageDown switch Tabs. All are commands in the command registry.
- [ ] A Tab shows its Session's name, or the terminal title when the Session has no name. Double-clicking a Tab renames the Session on the Host.
- [ ] The new-tab menu lists the Host's detached and Interrupted Sessions above 'New session'.
- [ ] A Tab closes when its Session Ends.
- [ ] Golden images cover the tab strip and title bar states.
