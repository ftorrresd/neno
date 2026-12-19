# 03: [hosts.local] in the config

**What to build:** `local` is a reserved Host name: `[hosts.local]` may set `theme` and `clipboard-write`, SSH settings there are errors, an ssh_config alias called `local` gets a warning, and Recipes accept `host = "local"`.

**Blocked by:** 01 (Tracer: neno opens on the Local Host)

**Status:** ready-for-agent

- [ ] `neno config check` reports `address`, `user`, `port` or `identity-file` under `[hosts.local]` with their line numbers.
- [ ] A warning names a `local` alias in `~/.ssh/config`.
- [ ] A Recipe Tab with `host = "local"` opens on the Local Host.
- [ ] The configuration skill gains a `[hosts.local]` section whose examples pass `neno config check`.
