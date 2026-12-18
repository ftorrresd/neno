# 11: SSH with keys or the agent, and neno's own host-key checking

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The headless client core library connects to a Host over SSH with neno's built-in client, using a private key or the user's ssh-agent. Host keys are checked by neno itself (ADR 0008), so revoked keys are refused and the user's OpenSSH files are never modified.

**Blocked by:** 01 (Build skeleton: a static neno-server with libghostty-vt)

**Status:** resolved

- [x] The client core library connects to the container Hosts using russh with a statically linked crypto backend and no OpenSSL.
- [x] OpenSSH, PKCS#8 and PuTTY private keys work, encrypted or not. Passphrases come through a callback.
- [x] ssh-agent keys work through `SSH_AUTH_SOCK`, and the agent is never forwarded.
- [x] Host keys are checked against the user's OpenSSH known_hosts and neno's own file, with wildcard host patterns, tab-separated fields and `@revoked` handled.
- [x] A new host key goes to a callback with its fingerprint. Accepting it writes only to neno's own file.
- [x] A changed host key blocks the connection until the user explicitly trusts the new key. When the OpenSSH file holds the outdated key, the error tells the user to run `ssh-keygen -R <host>`.
- [x] Non-standard ports work.

## Comments

- Deviation (design): a changed host key gets no callback. `connect` fails with `SshError::HostKeyChanged` (fingerprints, outdated lines, `ssh-keygen -R` advice); the explicit trust step is `KnownHosts::trust(host, port, key)` followed by a reconnect. Only new keys go to `Prompter::confirm_new_host_key`.
- Choice: neno's own known_hosts file defaults to `$XDG_CONFIG_HOME/neno/known_hosts` (`~/.config/neno/known_hosts`); M19 may move it. It is written with plain (unhashed) names, mode 0600, replaced atomically under a lock file.
- Left to M12: certificates held in the agent are skipped, and partial-success (multi-step) logins count as refused.
- Not tested: rejection of channels a hostile Host opens towards the Client (agent, forwarding, X11); sshd never opens them unasked. Tested instead: no agent forwarding is requested (`SSH_AUTH_SOCK` stays unset on every distro).
- `@cert-authority` lines are ignored (host certificates are P1, ADR 0008).
- "No OpenSSL" checked by hand: no `openssl-sys` in `cargo tree`, and the test binaries need only libc, libm and libgcc_s, with AWS-LC linked statically. The Client's ELF audit belongs to ticket 39.
- If the user takes longer than the Host's `LoginGraceTime` (120 s by default) to answer the host-key question, sshd drops the connection; the key is already trusted, so the next connect doesn't ask again.
- Resolved: merged into integration/all-specs in 1db9e60 (branch ticket/M11); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
