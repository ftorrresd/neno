# No session daemon: the bridge talks to workers directly

The original design put a per-user daemon on each host (session registry, routing, recovery, quotas) in front of one worker process per Session. We dropped the daemon. Each worker already owns everything that matters for its Session: the PTY, the shell, the terminal state and its persistence. The bridge started over SSH finds workers through their sockets and on-disk session records, and connects to them directly. Reboot recovery only ever happens when a Client connects, so the bridge runs it itself while holding a lock. Each worker enforces its own storage quota.

## Consequences

- There is no daemon process, so no daemon startup locking, no daemon crash or restart path, and no daemon memory budget. The `neno-server daemon` subcommand is gone.
- Nothing does cross-session housekeeping while no Client is connected. For example, old Drops are only cleaned up when a Client connects.
