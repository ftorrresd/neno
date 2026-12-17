# 02: A Session runs a shell, and attach shows it live

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Creating a Session starts a detached worker that owns a PTY running the user's login shell and a headless libghostty-vt terminal fed with everything the shell prints. A simple debug attach command, run from any terminal on the Host, shows the Session live, sends keystrokes and window size, and detaches while the Session keeps running. It speaks the same framed protocol the bridge will use later.

**Blocked by:** 01 (Build skeleton: a static neno-server with libghostty-vt)

**Status:** ready-for-agent

- [ ] The worker is spawned detached (`setsid`, inherited descriptors closed, standard streams redirected) before any multithreaded runtime starts, and survives the attaching terminal and SSH session ending.
- [ ] The shell is `$SHELL` as a login shell, started from a scrubbed environment: `HOME`, `USER`, `LOGNAME`, `SHELL`, a default `PATH`, `TERM=xterm-256color`, `COLORTERM=truecolor`, `LANG=C.UTF-8` and `NENO_*` variables.
- [ ] The worker's terminal has an explicit scrollback limit (20,000 lines by default) and parser continuation tracking turned on before the first byte.
- [ ] State lives in a per-machine directory keyed by `/etc/machine-id` (hostname fallback) under the XDG state and cache homes. Sockets live under `XDG_RUNTIME_DIR`, with a short private fallback. Directories are 0700 and files 0600 (ADR 0005).
- [ ] Process identity is checked by boot ID plus PID start time, and stale sockets are handled.
- [ ] Frames use a documented big-endian length prefix, a 1 MiB maximum and a versioned Protobuf envelope. Invalid or unknown messages get structured error codes.
- [ ] Test: create a Session, attach, run `echo hi` and see the output, detach, and confirm the Session is still running.
