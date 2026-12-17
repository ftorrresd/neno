# 16: Reconnect after a dropped network

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** When the network drops, the client core reconnects on its own and re-syncs every attached Session, without losing or duplicating keystrokes. One unreachable Host never holds up another.

**Blocked by:** 12 (Password, keyboard-interactive and certificate logins), 15 (Attach to a Session through the bridge (headless))

**Status:** ready-for-agent

- [ ] Each Host has a connection state machine (disconnected, connecting, authenticating, installing, connected, reconnecting, authentication-required, failed), and its state is visible to callers.
- [ ] A dropped link is detected by heartbeats and reconnected with exponential backoff and jitter. Attached Sessions re-sync as in ticket 03.
- [ ] Input is refused while not connected, and input whose delivery is uncertain is never replayed.
- [ ] A password is reused from memory. A login that needs a fresh one-time code asks again.
- [ ] With two Hosts, cutting one's network never delays the other (tested by cutting a container's network).
