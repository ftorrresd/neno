# 25: Title bar and Tabs

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** A Host's window has a proper title bar with Tabs in it, and many Tabs, each showing one Session. Closing a Tab Detaches. The new-tab menu brings back detached and Interrupted Sessions. This ticket also builds the basic widget kit that every later screen uses.

**Blocked by:** 06 (Session list, names, Terminate and Ended), 21 (A window shows a live Session), command-palette 01 (Command registry and key bindings)

**Status:** resolved

- [x] The widget kit has a text field with IME, buttons, lists, modal dialogs and a progress view.
- [ ] On GNOME, neno draws its own title bar with the Tabs in it, with move, resize and window-menu behaviour. winit's built-in GNOME title bar (the `wayland-csd-adwaita` feature) is off.
- [x] Ctrl+Shift+T opens a new Tab, Ctrl+Shift+W closes one (Detach), and Ctrl+PageUp/PageDown switch Tabs. All are commands in the command registry.
- [x] A Tab shows its Session's name, or the terminal title when the Session has no name. Double-clicking a Tab renames the Session on the Host.
- [x] The new-tab menu lists the Host's detached and Interrupted Sessions above 'New session'.
- [x] A Tab closes when its Session Ends.
- [x] Golden images cover the tab strip and title bar states.

## Comments

- G04 (groundwork, branch `ticket/G04`): neno's widget kit is in `crates/neno-render/src/ui/` (`neno_render::ui`), not yet in a window. `TitleBar` draws the Host name, the Tabs (active, Alert dot, read-only lock, close button, overflow with scroll buttons that show an Alert dot for hidden Tabs), the new-tab `+` and `⌄` menu button, the drag area and minimise/maximise/close in a Theme's chrome colours at any scale; its layout and hit-testing are pure arithmetic. `WindowUi` routes pointer events to `UiAction`s (move on a 4 lp drag, double-click maximise, edge resize, window menu on right click, activate on press, rename on double-click, close on × or middle click, new Tab, open the new-tab menu below its button) and keys to commands or the terminal, and `ListPicker::menu()` is the new-tab menu. Golden images: `tests/golden/ui_title_bar_*` (Tokyo Night, Catppuccin Latte, overflow, unfocused, 1.5x, 2x). Still to do here: wiring into the window with real Sessions and commands, Tab drag-reordering, rename-in-place, the menu's Session list, and Seam 2 tests against a Host. API notes: `notes/widgets.md`. No boxes ticked.
- M25 (branch `ticket/M25`): every window draws its own title bar with its Tabs (`decorations: false` on all desktops, so KDE and X11 get it too); the code is `crates/neno/src/app/connection/{tabs,title_bar}.rs` and `view.rs`, the Seam 2 tests `crates/neno/tests/tabs.rs`. Tabs are labelled with the Session's name, else the terminal title (new `neno_vt::Terminal::title`), else "Session".
- Unverified: the GNOME criterion is left unticked: there is no GNOME session here. The undecorated window, maximise and restore pass a display test on WSLg's Wayland (Weston) and X11 (`cargo test -p neno-platform --test title_bar`), and `cargo test -p neno --test display` passes on both. Move, edge resize and the window menu are verified only through Seam 2 tests (the right `Surface` calls on press or drag), not with a real pointer button held down.
- Unverified: the window menu on X11 is a no-op in winit 0.31 (`show_window_menu`); a right click on the title bar does nothing there.
- Unverified: no real input method was used; IME preedit and commit into the rename dialog's field are tested through `Event::ImePreedit`/`ImeCommit`.
- Deviation: double-clicking a Tab opens a "Rename session" dialog (field prefilled with the name, placeholder the terminal title, empty clears the name) instead of editing the name in place in the Tab.
- Deviation: a press on a Tab shows it at once (as in browsers); dragging a Tab moves the window. Tabs can't be reordered by dragging.
- Deviation: closing the last Tab (Ctrl+Shift+W or its ×) closes the window; its Session is Detached like the others. A Tab that can't attach closes and a dismissible Warning banner says why (if it was the only Tab, the window says why instead).
- New-tab menu: Sessions that are Running with nobody attached, or Interrupted, and not shown in this window, oldest first (to the second, then by ID); it shows "Looking for detached sessions…" until the Host answers. Choosing an Interrupted one Recovers it.
- P01's config problem is also a Warning banner now (dismissible; it comes back on the next problem and goes when the file is fixed); the window title keeps its suffix.
- For M23: `Event::Pointer` goes to the title bar's widgets first (`connection/title_bar.rs::pointer`); what they leave reaches `terminal_pointer` (M24's selection, `connection/clipboard.rs`) in the terminal area's coordinates (the window's minus `ui.terminal_area()` origin). Mouse reports belong there too.
- Resolved: merged into integration/all-specs in 36a8d97 (branch ticket/M25); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
- Manual by design: the GNOME title bar is release checklist items S2 and S3 (`docs/release-checklist.md`); the box stays unticked. The `wayland-csd-adwaita` half is now tested (`neno-platform --test dependencies`, fe9c3b3).
