# 05: Local Host diagnostics

**What to build:** `neno --doctor` reports the Local Host's findings as `neno-server doctor` does on a Host, the logout report covers local Sessions, and a local bridge that dies reconnects by itself.

**Blocked by:** 01 (Tracer: neno opens on the Local Host)

**Status:** ready-for-agent

- [ ] `neno --doctor` includes the Local Host's findings (noexec or full home, logind killing processes at logout).
- [ ] Local Sessions that ended while the computer kept running appear in the logout report with their causes.
- [ ] Test: killing a local bridge process brings its Tab back through reconnecting.
