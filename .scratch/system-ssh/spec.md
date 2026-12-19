# Connecting through the user's own ssh

Status: ready-for-agent

The first of four specs from one design session, built in this order: this one, `local-host`, `many-hosts-per-window`, `edit-config`. It uses the vocabulary in GLOSSARY.md. It follows ADR 0018, which replaces ADR 0008 and amends ADR 0009. It replaces the `neno-mvp` spec's built-in SSH client: user stories 3–17, and "neno connects over SSH with its own built-in SSH client".

## Problem Statement

My Hosts work from my terminal but not from neno.

- **Hosts behind gateways.** aite2 and musicgate are reached through a gateway with `ProxyCommand ssh gate nc %h 22` in my `~/.ssh/config`. neno ignores `ProxyCommand` and tries to reach them directly, so it fails with "Temporary failure in name resolution".
- **Logging in once.** I log in to lxplus once a day, and my `ssh` reuses that login through `ControlMaster`. neno doesn't, so it asks me for my password or OTP again, or reports that lxplus "refused every authentication method".
- **Everything else my ssh does.** Kerberos, `ProxyJump`, hardware keys, agents my desktop provides and certificates are all handled by my `ssh`. A second SSH implementation inside neno will always lag behind OpenSSH.

If `ssh lxplus` works in my terminal, `neno --connect lxplus` should work too, with the same logins and the same prompts.

## Solution

neno connects to every remote Host by running the user's own `ssh`, as `ssh <host>` would, once per Host.

- **One login per Host.** Everything neno needs on that Host travels inside that one run: installing `neno-server`, the Host's list of Sessions, every Tab and every Transfer.
- **The user's ssh_config applies in full.** neno adds no options of its own, so `ControlMaster`, `ProxyCommand`, `ProxyJump`, GSSAPI, agents and `known_hosts` all behave as they do in the terminal.
- **Prompts are dialogs.** Every question `ssh` asks (a password, a passphrase, a one-time code, "are you sure you want to continue connecting?") appears as a neno dialog.
- **The built-in client is removed.**

## User Stories

1. As a user whose Host is behind a gateway (`ProxyCommand`), I want neno to reach it the way `ssh` does, so that aite2 and musicgate connect.
2. As a user of `ProxyJump`, I want neno to go through my jump hosts, so that I don't rewrite my config for neno.
3. As a user of `ControlMaster`, I want neno to reuse the login my terminal already made, so that lxplus doesn't ask for my password or OTP again.
4. As a user without `ControlMaster`, I want to log in once per Host however many Tabs I open, so that a password Host doesn't ask me again for every Tab.
5. As a user, I want a Transfer and every Tab of a Host to share that one login, so that dropping a file never asks me to log in.
6. As a Kerberos user, I want neno to log in with my ticket as `ssh` does, so that GSSAPI Hosts work.
7. As a user of a hardware key or a desktop agent, I want neno to use whatever my `ssh` uses, so that my keys never pass through neno.
8. As a user, I want password, passphrase and one-time-code prompts from `ssh` shown as neno dialogs, so that I can log in without a terminal.
9. As a user, I want `ssh`'s "are you sure you want to continue connecting?" shown as a neno dialog with the key's fingerprint, so that I can check a new Host's key.
10. As a user, I want prompts from my gateway's own `ssh` (inside a `ProxyCommand`) shown the same way, so that every hop can ask me.
11. As a user who cancels a prompt, I want the Host to wait for me to log in again, rather than retry by itself, so that neno never loops on a prompt I refused.
12. As a user, I want host keys checked by my `ssh` against my `known_hosts`, under my `StrictHostKeyChecking`, so that neno trusts exactly what my terminal trusts.
13. As a user, I want neno's settings for a Host (`address`, `user`, `port`, `identity-file`) passed to `ssh` as its arguments, so that a Host defined only in neno's config works too.
14. As a user, I want every other setting to come from my `~/.ssh/config`, so that I keep one place for SSH settings.
15. As a user, I want neno to add no SSH options of its own, so that nothing neno does surprises me compared with my terminal.
16. As a user whose connection fails, I want to see `ssh`'s own message, so that I can fix the problem as I would in a terminal.
17. As a user, I want the Host's state (connecting, logging in, installing, connected, reconnecting, needs login, failed) shown while `ssh` runs, so that I know what neno is waiting for.
18. As a user, I want a dropped link reconnected by running `ssh` again, with backoff, so that my Tabs come back by themselves.
19. As a user with keys, an agent or a surviving master connection, I want a reconnect to need nothing from me, so that a network blip is invisible.
20. As a user who logs in with a password and no `ControlMaster`, I want a reconnect to ask me again, as `ssh` would, so that neno never keeps my password.
21. As a user connecting a Host for the first time, I want installing `neno-server` to happen inside the same login, so that a password Host asks me only once.
22. As a user, I want installation to keep its specific explanations (noexec home, full disk, unsupported platform), so that I know what to fix on the Host.
23. As a user of a Host that has an older `neno-server` Release, I want neno to keep serving my existing Sessions on their own Release, so that connecting never disturbs them.
24. As a user who declined an Update, I want new Sessions to keep running on the Host's older Release, so that my decision holds.
25. As a user, I want neno to install its own Release on a Host without asking, since that alone changes nothing about my Sessions, so that every feature can reach the Host.
26. As a user without `ssh` installed, I want neno to say it needs OpenSSH and name the package to install (`openssh-clients` or `openssh-client`), so that I can fix it at once.
27. As a user with an `ssh` older than 8.4, I want neno to say it needs a newer one, so that prompts don't silently fail.
28. As a user, I want `neno --doctor` to report the `ssh` neno will run and its version, so that I can check my setup before connecting.
29. As a user who accepted Host keys in an older neno, I want `ssh` to ask me about those Hosts once more, so that from now on only my `known_hosts` decides.
30. As a user, I want neno never to write to my `~/.ssh` files itself, so that only my `ssh` changes them.
31. As a user whose `ssh_config` forwards my agent to a Host (`ForwardAgent yes`), I want neno to forward it exactly as my terminal does, so that `git` on the Host works the same.
32. As a user, I want my Tabs' keystrokes to stay responsive while a large Transfer runs over the same login, so that sharing one `ssh` costs nothing in latency.
33. As a user, I want one Tab's busy program never to delay another Tab or the Host's list of Sessions, so that sharing one `ssh` costs nothing in fairness.
34. As a user, I want the host picker to keep offering my `~/.ssh/config` aliases, so that I can open any Host I already use.
35. As a user of an older neno (0.0.1) on another computer, I want it to keep working with Hosts this neno has connected to, so that my computers needn't be on the same version.
36. As a developer, I want the client core tested against the container Hosts through the real `ssh`, so that the path users take is the path tested.

## Implementation Decisions

- **One `ssh` run per Host.** A Host's Connection starts the system's OpenSSH `ssh` as a child process, with no controlling terminal.
  - **Command line:** `ssh -T [-l USER] [-p PORT] [-i IDENTITY] -- ADDRESS BOOTSTRAP`. `-T` says no terminal is wanted. The bracketed arguments come from the Host's entry in neno's config when set. Nothing else is added: the user's ssh_config applies in full, `ControlMaster` and `ProxyCommand` included.
  - **Environment:** neno's own, plus `SSH_ASKPASS` (neno's helper), `SSH_ASKPASS_REQUIRE=force` and the helper's private socket.
  - **Version check:** neno runs `ssh -V` before the first connection and refuses OpenSSH older than 8.4, the first release with `SSH_ASKPASS_REQUIRE`.
- **The bootstrap is the remote command:** a small POSIX sh program built from the existing install scripts.
  - It probes the Host, takes the install lock, and looks for this Client's Release.
  - If the Release is missing, it reads the binary from the stream, stages it privately, checks it with `neno-server version --sha256`, and renames it into place.
  - It then `exec`s that Release's `neno-server mux --stdio`.
  - Install failures are reported on the stream before the mux starts, and keep today's `InstallError` explanations.
- **A new `neno-server mux --stdio`** carries numbered channels over the one stream.
  - **Frames:** open, data, close and credit, using the same framing and size limit as the bridge protocol. Messages are added to the schema, never renumbered.
  - **Flow control:** per-channel credit, with round-robin sending, so that no channel, a Transfer included, delays another beyond today's window bounds.
  - **Channels:** each one runs `bridge --stdio` or `transfer --stdio` of a named installed Release as a child process and relays its stdio. That Release is the mux's own unless the Client names another, so an older Release's Sessions are served by that Release's own bridge (ADR 0009).
  - **Heartbeats:** `Ping` heartbeats run on the mux.
- **The client core's Launcher** loses its SSH variant (russh exec channels) and gains a mux variant: opening a channel is a mux open. The local-process variant stays; the `local-host` spec uses it.
- **Connection states, as the core reports them:**
  - **connecting:** `ssh` has started.
  - **authenticating:** a prompt is open.
  - **installing:** the bootstrap is installing.
  - **connected:** the mux has said `Hello`.
  - **reconnecting:** the link dropped; a new `ssh` runs with backoff and jitter.
  - **needs login:** `ssh` exited 255 after an authentication failure or a cancelled prompt. It waits for the user's "Log in".
  - **failed:** any other exit. It shows the last lines of `ssh`'s stderr verbatim.
- **Prompts go through askpass.** `SSH_ASKPASS` names the `neno` executable itself, in a hidden mode.
  - It sends each prompt over its private socket to the Connection that ran `ssh`, which asks its prompt handler and prints the answer.
  - Input is hidden unless `SSH_ASKPASS_PROMPT=confirm`, which is a yes/no question.
  - Cancelling exits non-zero.
  - The client core takes the helper's path and a prompt handler, so the GUI shows dialogs and tests answer in code.
  - Prompts from a `ProxyCommand`'s own `ssh` arrive the same way, because they inherit the environment.
- **Removed:**
  - russh and its aws-lc-rs backend, and their entries in the licence notices;
  - the built-in authentication (key files, certificates, the agent client, passwords, keyboard-interactive);
  - neno's host-key checking and its own `known_hosts` file, which is no longer read and has nothing migrated from it;
  - resolving ssh_config for connecting, and the warnings about directives neno didn't support.

  Kept: reading ssh_config's Host aliases for the host picker and for config checks.
- **Updates (amends ADR 0009):** this Client's Release is installed on every Host it connects to, without asking, because the mux needs it. The Update question now decides which Release new Sessions run on, as the glossary's **Update** says. Declining keeps new Sessions on the older Release, served through the mux by that Release's bridge. Moves and Recovery onto the newest installed Release are unchanged.
- **The config:** no new setting. A Host entry's `address`, `user`, `port` and `identity-file` become `ssh`'s destination and `-l`, `-p` and `-i`. `neno config check` and the configuration skill describe them as `ssh` arguments.
- **`neno --doctor` and the bridge's `Diagnose`:** the Client reports the `ssh` it would run (path and version) and whether that version is new enough.
- **Older Clients:** `neno-server`'s `bridge --stdio` and `transfer --stdio` stay as they are, so older Clients keep working against Hosts this Client has installed on.
- **Docs:**
  - ADR 0018;
  - the `neno-mvp` spec's SSH user stories marked as replaced by this spec;
  - AGENTS.md's client-core and server descriptions;
  - the README's requirements, which gain OpenSSH 8.4 or newer, together with the `release-publishing` spec's Install section.

## Testing Decisions

- A good test drives the client core's public API (`HostSessions`, `Connection`, `Transfers`) against a real Host, and asserts what the user would see: the Connection's states, the prompts asked and how many, the Sessions and their screens, the files that arrive. It never asserts which frames or processes neno used.
- **Seam 1 is unchanged:** the client core against the container Hosts.
  - **Setup:** the core runs the test machine's real `ssh` in a sandboxed home with its own `~/.ssh/config`, keys and `known_hosts`. A test prompt handler answers prompts and counts them. The test machine needs OpenSSH 8.4 or newer, which CI's runner has.
  - **Logging in:** a key login; a password Host asked once for three Tabs and a Transfer; a one-time code; a host-key question accepted, and refused.
  - **Reaching the Host:** `ProxyCommand` through a second container acting as the gateway; `ProxyJump`; a `ControlMaster` already up means no prompt at all.
  - **Installing:** the first install inside the one login. A Host holding only an older Release gets this Release installed, its Sessions stay on their own, and new Sessions follow the Update decision.
  - **Reconnecting:** after a cut link (`Host::cut_network`), it reconnects by itself with a key and asks again with a password.
  - **Failures:** `ssh` missing from PATH; an `ssh` reporting 8.3; `ssh`'s stderr shown on failure.
- **The mux is tested through its stdio,** as `neno-server`'s bridge tests drive the bridge:
  - channels are independent;
  - credit-based flow control works;
  - a flood on one channel doesn't delay a keystroke on another beyond the window bound;
  - a channel runs another installed Release's bridge;
  - malformed frames are refused.

  The mux's frames become a fuzz target.
- **Container tests** end with their distro's name and are listed in `CONTAINER_TESTS`. The compatibility matrix gains the older Release served through the mux.
- **Prior art:**
  - the client core's container tests of Sessions, reconnecting, installing and Transfers;
  - `neno-server`'s bridge and transfer tests;
  - `neno-test-hosts`' network cuts and per-Host options;
  - the protocol fuzz targets.
- **Tests removed with the built-in client:** authentication methods, key file formats, neno's `known_hosts` checking, and ssh_config resolution for connecting.

## Out of Scope

- Any built-in SSH client or fallback.
- Remembering passwords between `ssh` runs.
- Migrating neno's old `known_hosts` file.
- SSH options added by neno.
- A Windows Client.
- The Local Host, which needs no SSH and has its own spec.

## Further Notes

- **The three Hosts that failed** (`ssh -G`):
  - aite2 is `ProxyCommand ssh gate nc %h 22`.
  - musicgate is `HostName lx3acms1` with `ProxyCommand ssh rwthgate nc %h 22`, and rwthgate itself goes through `gate`.
  - lxplus refuses `id_ed25519`, and outside neno it is reached through a `ControlMaster` socket that was logged in earlier.
- **The ssh-agent:** one is running on the desktop, but `SSH_AUTH_SOCK` isn't set in the user's session. That is a matter for the desktop's configuration, not for neno.
- **Supported distributions:** AlmaLinux 9 (OpenSSH 8.7), Ubuntu 22.04 (8.9) and Debian 12 (9.2) all meet the 8.4 minimum.
