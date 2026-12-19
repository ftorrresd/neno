# 02: Tracer: a Host through one ssh run

**What to build:** A Host with a key login and this Client's Release already installed lists, creates and attaches Sessions through one `ssh -T … neno-server mux --stdio` run, including a Host behind a `ProxyCommand` gateway like aite2. The Connection reports connecting, connected and failed, with `ssh`'s own message on failure. A Host entry's `address`, `user`, `port` and `identity-file` become `ssh`'s destination, `-l`, `-p` and `-i`. Until the built-in client is removed (08), this path is used when `NENO_SYSTEM_SSH=1` is set.

**Blocked by:** 01 (Prefactor: one seam for reaching a Host)

**Status:** ready-for-agent

- [ ] `neno-server mux --stdio` carries open, data and close for `bridge` and `transfer` channels of a named installed Release, its own by default; its messages are added to the schema, never renumbered.
- [ ] The client core starts `ssh` without a controlling terminal, adding only `-T` and the Host's own settings; the user's ssh_config applies in full.
- [ ] A container test with a key login lists, creates and attaches Sessions through the mux.
- [ ] A container test reaches a Host through a second container used as its `ProxyCommand` gateway.
- [ ] When `ssh` fails, the Connection's failure shows the last lines of its stderr.
