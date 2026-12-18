# 02: A Session runs a shell, and attach shows it live

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Creating a Session starts a detached worker that owns a PTY running the user's login shell and a headless libghostty-vt terminal fed with everything the shell prints. A simple debug attach command, run from any terminal on the Host, shows the Session live, sends keystrokes and window size, and detaches while the Session keeps running. It speaks the same framed protocol the bridge will use later.

**Blocked by:** 01 (Build skeleton: a static neno-server with libghostty-vt)

**Status:** resolved

- [x] The worker is spawned detached (`setsid`, inherited descriptors closed, standard streams redirected) before any multithreaded runtime starts, and survives the attaching terminal and SSH session ending.
- [x] The shell is `$SHELL` as a login shell, started from a scrubbed environment: `HOME`, `USER`, `LOGNAME`, `SHELL`, a default `PATH`, `TERM=xterm-256color`, `COLORTERM=truecolor`, `LANG=C.UTF-8` and `NENO_*` variables.
- [x] The worker's terminal has an explicit scrollback limit (20,000 lines by default) and parser continuation tracking turned on before the first byte.
- [x] State lives in a per-machine directory keyed by `/etc/machine-id` (hostname fallback) under the XDG state and cache homes. Sockets live under `XDG_RUNTIME_DIR`, with a short private fallback. Directories are 0700 and files 0600 (ADR 0005).
- [x] Process identity is checked by boot ID plus PID start time, and stale sockets are handled.
- [x] Frames use a documented big-endian length prefix, a 1 MiB maximum and a versioned Protobuf envelope. Invalid or unknown messages get structured error codes.
- [x] Test: create a Session, attach, run `echo hi` and see the output, detach, and confirm the Session is still running.

## Comments

- Unverified: surviving logout on Hosts where logind has `KillUserProcesses=yes`. The worker stays in the login's scope; the containers and this WSL2 machine have no logind. Survival is tested for a killed attacher, an ended SSH login (all six container Hosts), and a deleted `XDG_RUNTIME_DIR/neno`.
- "Before any multithreaded runtime" holds by construction: `setsid` and closing descriptors run first in the worker, which then starts a current-thread runtime. No test observes the ordering.
- Scrollback: libghostty-vt drops whole pages, so a 20,000-line limit keeps about 19,400 to 19,950 rows at 80 columns, never more. The limit and continuation tracking are tested in `neno-vt`. The worker uses those defaults, but no message reads its terminal yet.
- Attach doesn't replay the screen yet: an attacher sees only output from after it attached (M03/M04).
- Signals 1 to 31 are reset to their defaults before the shell starts. The C library's reserved real-time signals (32, 33) can't be reset without `unsafe` and may stay ignored.
- The attaching side doesn't check the worker's uid. It relies on the socket directory being 0700 and owned by the user, which is checked. The worker checks every peer's uid.
- Resolved: merged into integration/all-specs in f334a89 (branch ticket/M02); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
- Validation (be133f2): a worker refuses to detach once a second thread runs (269140f, `worker::tests::detaching_is_refused_once_a_thread_runs`), and the hostname fallback for the machine key is tested (2904b00, `layout::tests::without_a_machine_id_the_hostname_names_the_machine`).
