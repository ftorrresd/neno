# 27: Authentication and host-key dialogs

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Every prompt the SSH layer can raise has a dialog, and every window shows its connection state, so the user always knows what's happening.

**Blocked by:** 12 (Password, keyboard-interactive and certificate logins), 16 (Reconnect after a dropped network), 26 (One window per Host, and the host picker)

**Status:** ready-for-agent

- [ ] Password and key-passphrase dialogs work.
- [ ] Keyboard-interactive prompts show each round, and a reconnect that needs a fresh one-time code asks again.
- [ ] A new host key shows its fingerprint and needs explicit acceptance.
- [ ] A changed host key blocks the window, offers an explicit trust step, and shows the `ssh-keygen -R <host>` advice when it applies.
- [ ] Each window shows its connection state (connecting, authenticating, installing, connected, reconnecting, needs authentication, failed).
- [ ] Installation errors (noexec, full disk, noisy login scripts and the rest) appear with their explanations.
