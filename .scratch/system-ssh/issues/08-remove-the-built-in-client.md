# 08: Remove the built-in client

**What to build:** neno connects to every remote Host only through the system's `ssh`. The built-in SSH client is gone.

**Blocked by:** 03 (Fair sharing on the mux), 04 (Prompts through askpass), 05 (Install inside the one login), 06 (Reconnecting, ControlMaster and ProxyJump), 07 (OpenSSH requirement and doctor)

**Status:** ready-for-agent

- [ ] russh and aws-lc-rs are gone from the dependency tree and from `licenses/`.
- [ ] The built-in authentication, neno's `known_hosts` checking and file, ssh_config resolution for connecting and the unsupported-directive warnings are removed; ssh_config aliases are still listed for the host picker and config checks.
- [ ] `NENO_SYSTEM_SSH` is gone; the system `ssh` is the only path.
- [ ] The removed code's tests are gone and every remaining test passes; the ELF audit still passes.
- [ ] AGENTS.md, the `neno-mvp` spec's SSH stories (marked replaced), the configuration skill's Host fields (as `ssh` arguments) and the README's requirements (OpenSSH 8.4 or newer) are updated.
