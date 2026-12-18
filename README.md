# neno

A Linux desktop terminal whose shells live on remote Hosts.

You add a Host, and neno connects over SSH with its own built-in client. On first connect it installs its own unprivileged `neno-server` into your home directory, with no root, no package manager and no internet access needed on the Host. Every shell is a **Session** that keeps running on the Host when you close a Tab, quit neno, lose the network or switch computers. neno reconnects by itself and brings the screen back as it was.

- **One window per Host**, with as many Tabs as you like. neno restores your windows and Tabs when it starts.
- **Reboots are survivable.** After the Host restarts, attaching a Session Recovers it: a fresh shell in the same directory, with the old screen, scrollback and command history. Nothing is run again.
- **Files go where your coding agent can read them.** Drop a file or paste a screenshot into a Tab, and neno copies it to the Host and types its path. Shift+drop and `neno get` move files either way.
- **Alerts** tell you when a program in a background Tab or a detached Session needs you.
- **Recipes** open a set of named Tabs and type their commands, after you approve them.
- **Themes**, a **command palette** (Ctrl+Shift+P) and rebindable keys.
- **Updates are safe.** A newer neno works with the older `neno-server` already on a Host and asks before Updating it. Running Sessions are never disturbed.
- **Configuration is one TOML file**, and neno ships a skill so a coding agent can edit it for you (`neno skill install`).

## Status

neno has not been released yet. It runs on Linux x86-64 under X11 and Wayland. Hosts can be any x86-64 Linux back to CentOS 7. Shell integration covers bash and zsh. The test matrix covers AlmaLinux 8 and 9, Ubuntu 20.04 and 24.04, Debian 11 and CentOS 7. A Windows client is planned.

## Build and run

You need Rust and Zig. `rustup` picks up the toolchain pinned in `rust-toolchain.toml`. Zig `0.17.1` (`.zig-version`) builds libghostty-vt.

```bash
cargo xtask build-server
NENO_EMBED_SERVER=$PWD/target/x86_64-unknown-linux-musl/release/neno-server cargo build --release -p neno
```

Add a Host to `~/.config/neno/config.toml`. `~/.ssh/config` aliases work too.

```toml
[hosts.dev]
address = "dev.example.com"
user = "me"
```

```bash
target/release/neno --connect dev
```

`neno` alone opens the host picker, and `neno --doctor` explains what's missing on this machine. `neno config check` validates the config file.

## Development

- `AGENTS.md`: how the workspace is laid out, plus the rules for changing it.
- `GLOSSARY.md`: the project's terms (Host, Session, Tab, Release, Drop…).
- `docs/adr/`: the design decisions.
- `.scratch/`: the specs and tickets, with their validation records in `.scratch/validation/`.

`cargo test --workspace` needs neither containers nor a display. Each CI job is one `cargo xtask ci <job>` command, so you can run any of them locally: `hosts`, `compat`, `display`, `perf`, `fuzz`, `release` or `walkthrough`. The container jobs need podman.

## Licence

MIT or Apache-2.0, at your option (`LICENSE-MIT`, `LICENSE-APACHE`). Third-party notices are in `licenses/`, and `neno licenses` prints them.
