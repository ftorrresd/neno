# 07: OpenSSH requirement and doctor

**What to build:** neno needs OpenSSH's `ssh` 8.4 or newer. A missing or older `ssh` is explained with the package to install, and `neno --doctor` and the bridge's `Diagnose` report the `ssh` neno would run.

**Blocked by:** 02 (Tracer: a Host through one ssh run)

**Status:** ready-for-agent

- [ ] `ssh -V` is checked before the first connection; a missing `ssh` names `openssh-clients` or `openssh-client`; an older one says 8.4 is needed.
- [ ] `neno --doctor` reports the path and version of `ssh` and whether it is new enough.
- [ ] Tests cover `ssh` off PATH and a fake `ssh` reporting 8.3.
