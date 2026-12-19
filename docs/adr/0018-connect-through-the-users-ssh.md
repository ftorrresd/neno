# neno connects through the user's own ssh, one run per Host

Supersedes ADR 0008. Amends ADR 0009.

neno had its own SSH client (russh), so it couldn't follow what users' `ssh` does every day: `ProxyCommand` and `ProxyJump` gateways, `ControlMaster` logins made once and reused, Kerberos, hardware keys, agents. Hosts that worked from a terminal failed in neno. neno now runs the system's OpenSSH `ssh` (8.4 or newer) for every remote Host, adding no SSH options beyond `-T` and the Host's own `user`, `port` and `identity-file` from neno's config, so the user's ssh_config applies in full. Prompts reach neno's dialogs through `SSH_ASKPASS`, and host keys are OpenSSH's business, under the user's `known_hosts` and `StrictHostKeyChecking`.

Each Host gets one `ssh` run. Its remote command installs this Client's `neno-server` if needed, then becomes `neno-server mux --stdio`, which carries the control channel, every Tab's channel and every Transfer, with per-channel flow control. So a password Host asks once, whatever the user's `ControlMaster` setting is.

## Considered Options

- **Keep the built-in client and teach it `ProxyCommand`.** This fixes gateways, but logins are still never shared with the terminal, and Kerberos, hardware keys and new OpenSSH features stay out of reach.
- **Both clients, chosen per Host.** This keeps two SSH implementations, with their tests, forever, for little gain on desktops that all ship OpenSSH.
- **One `ssh` run per channel.** This follows the user's config literally, but without `ControlMaster` every Tab logs in again.

## Consequences

- **Removed:** russh, its aws-lc-rs backend, neno's authentication code and neno's own `known_hosts` file. Hosts accepted only there are asked about once more, by `ssh`. ADR 0008's reasons were about russh's known_hosts helper; with OpenSSH checking keys they no longer apply.
- **A changed meaning for Update (ADR 0009):** the mux needs this Client's Release on the Host, so neno installs it without asking. **Update** now means letting new Sessions run on the newer Release. Declining keeps them on the older one, served by that Release's own bridge through the mux.
- **Passwords:** neno never sees a password except to pass it to `ssh`, and remembers none. A reconnect asks again unless a key, an agent or a master connection logs the user in.
- **A new requirement:** the Client needs OpenSSH's `ssh` 8.4 or newer on PATH, and `neno --doctor` checks it.
