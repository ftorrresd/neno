# 06: Reconnecting, ControlMaster and ProxyJump

**What to build:** A dropped link reruns `ssh` with backoff and jitter, needing nothing when a key, an agent or a master connection logs in, and asking again otherwise. A `ControlMaster` connection that is already up means no prompt. `ProxyJump` works.

**Blocked by:** 04 (Prompts through askpass)

**Status:** ready-for-agent

- [ ] Container test: a cut network goes through reconnecting back to connected, with a key and no prompt.
- [ ] With a password, the reconnect asks again (counted by the test's prompt handler), and no password is kept.
- [ ] With a master connection already up (`ControlMaster` and `ControlPath` in the sandbox's ssh_config), connecting asks nothing.
- [ ] `ProxyJump` through a second container works.
