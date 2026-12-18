# 37: Diagnostics

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Users can find out why something doesn't work, including over SSH with no display: both binaries have a doctor command, and the Client starts without a display for diagnostics.

**Blocked by:** 14 (Install neno-server on a Host), 21 (A window shows a live Session)

**Status:** resolved

- [x] `neno-server doctor` reports a noexec or full home, missing `XDG_RUNTIME_DIR`, and host policies that kill user processes at logout, each with an explanation.
- [x] `neno --version` and `neno --doctor` work with no display server.
- [x] Display libraries are loaded at runtime where possible (ADR 0010), and `neno --doctor` lists any that are missing.
- [x] The client core surfaces `neno-server doctor` findings when a Session doesn't survive a logout.

## Comments

- Unverified: systemd-logind on a booted Host. Containers run no systemd, so the tests fake it (`/run/systemd/system` plus a logind.conf drop-in) and the doctor reads logind's configuration files; the `loginctl` path was only run on the dev machine (KillUserProcesses=no).
- Unverified: a real logout ending a Session. The tests play it by sending the worker SIGTERM, as logind does to a login's processes.
- Deviation: the GUI doesn't show `HostSessions::logout_report()` yet (M37 kept off the desktop app while M22–M24/P01 were built); the client core surfaces it, and `diagnostics.md` in the notes says how to wire it.
- Deviation: winit and softbuffer already dlopened the display libraries; nothing display-related is DT_NEEDED (tested). softbuffer's tiny-xlib still dlopens libX11 and libX11-xcb in a static constructor at start when they exist (missing ones are ignored; `neno --version` works on a Host with none).
- Unverified: `neno --doctor` with some display libraries missing (one backend usable: warnings). Tested with all found (dev machine) and none (Ubuntu 24.04 container).
- KillUserProcesses=yes is an error when sshd's PAM stack runs pam_systemd, and a warning when it doesn't (logind then doesn't track SSH logins).
- Resolved: merged into integration/all-specs in b828379 (branch ticket/M37); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
