# 11: SSH with keys or the agent, and neno's own host-key checking

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The headless client core library connects to a Host over SSH with neno's built-in client, using a private key or the user's ssh-agent. Host keys are checked by neno itself (ADR 0008), so revoked keys are refused and the user's OpenSSH files are never modified.

**Blocked by:** 01 (Build skeleton: a static neno-server with libghostty-vt)

**Status:** ready-for-agent

- [ ] The client core library connects to the container Hosts using russh with a statically linked crypto backend and no OpenSSL.
- [ ] OpenSSH, PKCS#8 and PuTTY private keys work, encrypted or not. Passphrases come through a callback.
- [ ] ssh-agent keys work through `SSH_AUTH_SOCK`, and the agent is never forwarded.
- [ ] Host keys are checked against the user's OpenSSH known_hosts and neno's own file, with wildcard host patterns, tab-separated fields and `@revoked` handled.
- [ ] A new host key goes to a callback with its fingerprint. Accepting it writes only to neno's own file.
- [ ] A changed host key blocks the connection until the user explicitly trusts the new key. When the OpenSSH file holds the outdated key, the error tells the user to run `ssh-keygen -R <host>`.
- [ ] Non-standard ports work.
