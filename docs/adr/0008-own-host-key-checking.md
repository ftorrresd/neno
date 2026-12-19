# neno checks host keys itself instead of using russh's helper

Superseded by ADR 0018: neno connects through the user's own `ssh`, which checks host keys.

russh ships a known_hosts helper, but it silently skips `@revoked` lines, so a revoked host key would be accepted. It also breaks on tab-separated fields and does not support wildcard host patterns. neno therefore does its own host-key checking. It reads the OpenSSH known_hosts files (`~/.ssh/known_hosts`, or whatever `UserKnownHostsFile` and `GlobalKnownHostsFile` name in `~/.ssh/config`) and neno's own known_hosts file (`$XDG_CONFIG_HOME/neno/known_hosts`), and enforces `@revoked`. New or replaced keys are written only to neno's own file, never to the user's OpenSSH file. When the OpenSSH file holds an outdated key for a host, neno tells the user to run `ssh-keygen -R <host>`. Host certificates (`@cert-authority`) are P1.
