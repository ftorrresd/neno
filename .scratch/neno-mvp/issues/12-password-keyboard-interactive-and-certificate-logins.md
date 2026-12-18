# 12: Password, keyboard-interactive and certificate logins

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Hosts that need a password, a multi-round MFA challenge or an OpenSSH user certificate can be used. Passwords are kept in memory only and never leak.

**Blocked by:** 11 (SSH with keys or the agent, and neno's own host-key checking)

**Status:** resolved

- [x] Password authentication works through a callback. The password is kept in memory for the Client's lifetime and is never written to disk, logs or command lines (tests search the logs and files the Client writes).
- [x] Keyboard-interactive authentication works with several rounds of prompts.
- [x] OpenSSH user certificates work, both from a key file and through the agent.
- [x] Kerberos/GSSAPI, and hardware security keys used without an agent, fail with a clear 'not supported' error.

## Comments

- Verified by `NENO_CONTAINER_TESTS=1 cargo test -p neno-client-core --test auth` (27 tests; password, kbd-int and certificate logins on all six distros) plus `--test key_files` and `--test ssh_config`.
- Not verified: agent-held RSA certificates against OpenSSH < 7.8 (CentOS 7). The code signs them with SHA-1 as OpenSSH does, but this machine's ssh-agent refuses SHA-1 signatures (EL9 crypto policy). RSA certificates from a file on CentOS 7 and from the agent on AlmaLinux 9 are tested; Ed25519 agent certificates on all six.
- Not verified: hardware security keys through an agent (no FIDO token here). The security-key key files in `tests/keys/sk-*` are crafted fixtures, not made by a token.
- "The Client's lifetime" = the process: `SshTarget::new` uses the process-wide `Passwords::client()` store, keyed by user@host:port. A refused remembered password is forgotten and asked again.
- Keyboard-interactive answers go to russh as plain `String`s (its API), which russh does not zeroize; neno's own copies are `Secret`s.
- Keyboard-interactive rounds with no prompts are answered silently, not shown to the user.
- Deviation: authentication moved from `ssh/client.rs` to `ssh/auth.rs`; `SshTarget` gained `passwords` and `password_attempts`.
- Beyond the ticket: ssh_config's PasswordAuthentication, KbdInteractiveAuthentication, PreferredAuthentications, NumberOfPasswordPrompts and CertificateFile, left parsed but unused by M13, now shape `SshConfig::resolve`'s methods. Resolved targets now end with keyboard-interactive and password, as `ssh` does.
- Resolved: merged into integration/all-specs in 6804e46 (branch ticket/M12); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
