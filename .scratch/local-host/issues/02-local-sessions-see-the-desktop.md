# 02: Local Sessions see the desktop

**What to build:** A Local Host Session starts from the environment of the neno that creates it, without `TERM`, `COLORTERM` and `NENO_*`, so `xdg-open`, `wl-copy` and graphical programs work. A Session Recovered after a reboot gets the Recovering neno's environment.

**Blocked by:** 01 (Tracer: neno opens on the Local Host)

**Status:** ready-for-agent

- [ ] Create requests and Recovering attach requests carry the environment in new fields, never renumbered; remote Sessions are unchanged.
- [ ] Test: a variable set in the Client appears in a new local Session, and neno's own variables don't leak.
- [ ] Test: after `Sandbox::reboot`, the Recovered Session sees the new value.
