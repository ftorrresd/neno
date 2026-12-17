# Recovery restores no environment variables

The spec made restoring approved exported environment variables a P0 requirement (FR-015), using an allowlist and a denylist. We removed it. Recovery brings back the screen, scrollback, working directory and command history, and nothing else. The new shell gets the environment its login profile builds.

Restoring environment variables fights the login shell: saved `PATH` values duplicate or override profile changes, and saved values go stale. It also means writing values, and any secrets among them, to disk, and no denylist pattern catches every secret. The one case that seemed worth keeping was the active Python venv or conda environment. Even that was rejected: users re-activate it themselves, usually from the restored history.
