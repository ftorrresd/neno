# 13: ssh_config support

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Any alias from the user's `~/.ssh/config` works as a Host and connects as it would with `ssh`. Unsupported directives are reported rather than silently ignored.

**Blocked by:** 11 (SSH with keys or the agent, and neno's own host-key checking)

**Status:** resolved

- [x] `~/.ssh/config` is read fresh on every connect, with `Include` and `Match host/user` handled.
- [x] `HostName`, `User`, `Port`, `IdentityFile`, `IdentitiesOnly` and `UserKnownHostsFile` are honoured.
- [x] Directives that change how a connection is made but aren't supported (such as `ControlMaster`, GSSAPI, `ProxyJump`, `ProxyCommand`) produce a visible warning naming the directive.
- [x] Any alias can be used as a Host.

## Comments

- How "fresh on every connect" works: `SshConfig::resolve(&Destination)` reads `~/.ssh/config` (and its Includes) on every call, with no cache, and the caller resolves right before each `connect`. The connection state machine (ticket 16) must call `resolve` before every reconnect too. Warnings come back in `ResolvedHost::warnings` for the GUI to show; nothing displays them yet (no GUI).
- Choice: only the user's file is read, not `/etc/ssh/ssh_config`. On RHEL-family desktops that file turns on `GSSAPIAuthentication yes`, which would put a warning on every Host.
- Added to the SSH layer: `AuthMethod::AgentKeys { socket, key_files }`, which uses only the agent keys that match the identity files. With it, `IdentitiesOnly` works the way it does in `ssh`: an `IdentityFile` whose private key is only in the agent (a `.pub` file is enough) still logs in, and the agent's other keys aren't offered. No key is offered twice in one login, so a key the agent already offered never asks for its passphrase. The order matches `ssh`: agent keys for the identity files, then the agent's other keys, then the key files.
- Not yet used from ssh_config (ticket 12 adds the methods): `PasswordAuthentication`, `KbdInteractiveAuthentication`, `PreferredAuthentications`, `NumberOfPasswordPrompts`. `CertificateFile` produces a warning until ticket 12 supports it.
- Also honoured: `HostKeyAlias`, `GlobalKnownHostsFile`, `IdentityAgent`, `PubkeyAuthentication no`, `ConnectTimeout`, `ServerAliveInterval`/`ServerAliveCountMax` (0 keeps neno's own keepalive) and `RefuseConnection`, which is an error. `%` tokens, `~` and `${VAR}` expand as in OpenSSH 9.9; an unknown token or an unset variable is an error, as it is in `ssh`.
- Differences from `ssh`: `Match exec` and the other `Match` criteria neno can't evaluate (`localnetwork`, `tagged`, `command`, `version`, `sessiontype`) skip their block with a warning, and no command is ever run. An unknown keyword produces a warning, not an error (`ssh` refuses the whole file unless `IgnoreUnknown` lists it). A parse error names the file but has no line number, because ssh2-config doesn't report one. ssh's permission check on the config file isn't done.
- Verified against `ssh -G` (OpenSSH 9.9p1) in a fixture test, and by resolving all 32 aliases in this machine's real `~/.ssh/config`: host name, user and port matched every time.

- Validation (gap round): the window only printed the warnings on standard error. It now shows them in a dismissible banner (`~/.ssh/config for <host>: …`) when the Host is reached; `login_hosts::ssh_config_directives_neno_does_not_honour_are_named_in_the_window_on_almalinux_9`.
- Resolved: merged into integration/all-specs in d83c26f (branch ticket/M13); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
- Fix pass 471a59e (merged in 11c5e9e): a custom `UserKnownHostsFile` is read, never written; neno writes only its own file.
- The ssh_config banner above came with e8de01f (merged in 564e0fc).
