# 26: One window per Host, and the host picker

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** One neno process holds every window, and each Host has exactly one window. The host picker opens Hosts and adds new ones.

**Blocked by:** 19 (Config file and Workspace state), 25 (Title bar and Tabs)

**Status:** resolved

- [x] `neno --connect <host>` and `neno --new-window` reach the running instance instead of starting a second process.
- [x] Each Host has at most one window. Opening a Host that is already open focuses its window.
- [x] The host picker (Ctrl+Shift+N) lists configured Hosts and ssh_config aliases, and appears at startup when there's nothing to restore.
- [x] The 'Add host' form (address, port, user, authentication method) writes the Host into the config file, keeping its comments and formatting.
- [x] Two Host windows share one process, and a second window never costs a second login to the same Host.

## Comments

- Built on branch `ticket/M26`. Tests: `crates/neno/tests/windows.rs` (Client on a fake `Desktop`, local bridges: picker lists, filtering, Add host writes the file keeping comments, one window and one login per Host, picker reuse, goldens `host_picker`, `add_host_form`), `crates/neno/tests/instance.rs` (real binary hands `--connect`, `--new-window` and bare `neno` to a listening instance; stale socket; per display).
- The host picker is a window of its own (opened by Ctrl+Shift+N, `--new-window`, or at startup); a chosen Host takes that window over, or the picker closes and the Host's existing window is focused. It is not an overlay inside a Host window.
- "Authentication method" is a text field (`ssh-agent`, `password`, or a key file path): the widget kit has no choice/dropdown control, and the config file has no auth-method key, so only a key file is written (`identity-file`); `password` and `ssh-agent` write nothing (neno tries the agent, then asks for the password when connecting, ticket 27).
- Unverified: focusing an existing window on Wayland. winit 0.31 beta.5's Wayland `focus_window` is a no-op, so neno asks for attention instead; new windows opened for another `neno` command do get `XDG_ACTIVATION_TOKEN`/`DESKTOP_STARTUP_ID`. Not tried on GNOME/KDE; on WSLg, a second `neno --connect` handed over in ~6 ms and the running process opened the Host's window.
- Restoring the Workspace at startup is ticket 28: until then "nothing to restore" is always true and `neno` alone shows the picker.
- Resolved: merged into integration/all-specs in 7557167 (branch ticket/M26); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
