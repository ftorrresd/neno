# Server state is per machine and kept in files, not SQLite

Home directories are often shared between machines over NFS, for example the login nodes of an HPC cluster. If session state lived directly in `~/.local/state/neno`, connecting to `login2` would find `login1`'s sessions. With no running worker and an unknown boot ID, they would look Interrupted, and `login2` would recover them as duplicates. Session state and Drops therefore live in a per-machine directory keyed by `/etc/machine-id`, falling back to the hostname. Release binaries stay shared, because they are identical.

There is also no SQLite on the server. Each Session has its own directory holding a metadata file that only that Session's worker writes, replacing it atomically. Without a daemon (ADR 0001), a shared database would have many writers, possibly on several machines over NFS, where SQLite locking is unreliable.
