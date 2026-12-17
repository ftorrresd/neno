# 12: Password, keyboard-interactive and certificate logins

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Hosts that need a password, a multi-round MFA challenge or an OpenSSH user certificate can be used. Passwords are kept in memory only and never leak.

**Blocked by:** 11 (SSH with keys or the agent, and neno's own host-key checking)

**Status:** ready-for-agent

- [ ] Password authentication works through a callback. The password is kept in memory for the Client's lifetime and is never written to disk, logs or command lines (tests search the logs and files the Client writes).
- [ ] Keyboard-interactive authentication works with several rounds of prompts.
- [ ] OpenSSH user certificates work, both from a key file and through the agent.
- [ ] Kerberos/GSSAPI, and hardware security keys used without an agent, fail with a clear 'not supported' error.
