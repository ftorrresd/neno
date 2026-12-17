# 13: ssh_config support

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Any alias from the user's `~/.ssh/config` works as a Host and connects as it would with `ssh`. Unsupported directives are reported rather than silently ignored.

**Blocked by:** 11 (SSH with keys or the agent, and neno's own host-key checking)

**Status:** ready-for-agent

- [ ] `~/.ssh/config` is read fresh on every connect, with `Include` and `Match host/user` handled.
- [ ] `HostName`, `User`, `Port`, `IdentityFile`, `IdentitiesOnly` and `UserKnownHostsFile` are honoured.
- [ ] Directives that change how a connection is made but aren't supported (such as `ControlMaster`, GSSAPI, `ProxyJump`, `ProxyCommand`) produce a visible warning naming the directive.
- [ ] Any alias can be used as a Host.
