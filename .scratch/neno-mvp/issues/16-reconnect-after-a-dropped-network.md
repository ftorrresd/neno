# 16: Reconnect after a dropped network

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** When the network drops, the client core reconnects on its own and re-syncs every attached Session, without losing or duplicating keystrokes. One unreachable Host never holds up another.

**Blocked by:** 12 (Password, keyboard-interactive and certificate logins), 15 (Attach to a Session through the bridge (headless))

**Status:** resolved

- [x] Each Host has a connection state machine (disconnected, connecting, authenticating, installing, connected, reconnecting, authentication-required, failed), and its state is visible to callers.
- [x] A dropped link is detected by heartbeats and reconnected with exponential backoff and jitter. Attached Sessions re-sync as in ticket 03.
- [x] Input is refused while not connected, and input whose delivery is uncertain is never replayed.
- [x] A password is reused from memory. A login that needs a fresh one-time code asks again.
- [x] With two Hosts, cutting one's network never delays the other (tested by cutting a container's network).

## Comments

- Built in the client core (`neno_client_core::connection::Connection`, Seam 1); the GUI (M21) still shows its "Reconnecting comes with a later version" notice and needs wiring to the Connection.
- Read-only decision: a reconnect is a resumed attach (`Attach.resume`): it takes Control only from nobody or from the Client's own dead connection, so a read-only Client stays read-only; explicit attaches still take Control.
- AuthenticationRequired (refused or cancelled password/one-time code) and any failure of the first connect are never retried by themselves; the caller retries (`Connection::retry`).
- Heartbeat (15 s interval, 15 s timeout) and backoff (1 s doubling to 30 s) defaults are untuned; the tests use 1 s/2 s and 0.5 s/2 s.
- Not covered by a test: a Session on an older Release relinking through its own Release's bridge (the tests use the Client's own Release); sshd `MaxSessions` (10 channels per SSH connection) with many attached Sessions.
- "Never delays the other" is measured on one thread: the steady Host's slowest round trip stays under 1 s while the other Host's network is cut and while it is frozen (`podman pause`).
- Transfers are not resumed by the Connection; M35 should call `Transfers::reconnect` when it is Connected again.
- Resolved: merged into integration/all-specs in bc5fc07 (branch ticket/M16); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
- Fix pass 81f67d5 (merged in 11c5e9e): attaching again or reconnecting gives up with the reason (Failed) after repeated failures instead of retrying for ever; `reconnect::a_session_that_keeps_failing_to_attach_again_gives_up_with_the_reason`, `a_session_whose_bridge_cannot_start_gives_up_with_the_reason`.
- Validation fixes (50728dc, 0a9660c): a bridge that fails before its Hello is reported with its own error output, not "Broken pipe" (the `reconnect` flake).
