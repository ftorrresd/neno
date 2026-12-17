# Files move through neno-server, not SFTP

The original design used SFTP for installing `neno-server`, for Drops and for Transfers. SFTP gives no portable way to verify content, and some hardened hosts disable it. The Rust SFTP client (russh-sftp 4.0) is also young, with an open bug that fails pipelined transfers on slow links. Instead, once `neno-server` is installed, Drops and Transfers go through it over a separate SSH channel (`neno-server transfer`), so bulk data never queues behind keystrokes. On the Host, `neno-server` checks the SHA-256, resumes interrupted copies, sets private file modes, enforces quotas and renames files into place atomically.

Installation itself streams the binary over an SSH exec channel (`umask 077; cat > <staging path>`). The client checks the size, then runs the new binary once so it reports its own SHA-256. The client compares that against the expected digest before activating the release.

## Consequences

- neno never needs SFTP, so hosts with SFTP disabled work.
- The planned remote file browser (P1) also goes through `neno-server`.
