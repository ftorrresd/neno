# neno

## Agent skills

### Issue tracker

Issues and specs live as local markdown files under `.scratch/<feature>/`. See `docs/agents/issue-tracker.md`.

### Triage labels

The five default triage roles (needs-triage, needs-info, ready-for-agent, ready-for-human, wontfix), recorded as a `Status:` line in each issue file. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: `GLOSSARY.md` and `docs/adr/` at the repo root. See `docs/agents/domain.md`.

## Codebase

Cargo workspace. Rust is pinned in `rust-toolchain.toml`, Zig in `.zig-version`.

- `crates/neno-vt`: libghostty-vt behind a safe API. `build.rs` builds the pinned `vt-1.x` release with Zig and caches it in `~/.cache/neno/libghostty-vt/`. The only crate allowed `unsafe`; the workspace lints forbid it everywhere else. Side effects (`src/effects.rs`: replies to queries, clipboard writes) are off by default and turned on only by a Session's worker, never by a Client's replica (ADR 0006).
- `crates/neno-proto`: the bridge protocol. Frames are a 4-byte big-endian length (at most 1 MiB) and a Protobuf `Envelope` (`version`, `request_id`, one body); errors carry an `ErrorCode`. Messages are hand-written prost structs (no `protoc`); the schema and field numbers are in `src/messages.rs`. Add fields and messages, never renumber. `src/snapshot.rs` chunks and zlib-compresses snapshots and bounds them on receipt.
- `crates/neno-server`: the `neno-server` binary. Shipped fully static for `x86_64-unknown-linux-musl` with mimalloc; `neno-server version` prints the Release identity. One detached `neno-server worker` process per Session owns its PTY, login shell, headless terminal and Unix socket; there is no daemon (ADR 0001). `session create` starts one, `session attach ID` is a debug attach command, and `session list`, `session rename` and `session terminate` go through each Session's worker (`src/sessions.rs`), the only writer of its metadata file `session.json` (`record.rs` says how to add fields). Every screen event carries the Session's generation and a sequence number; an attach catches up by replay, a libghostty-vt snapshot or plain terminal output, and each connection's queue is bounded (`worker/sync.rs` says how). The worker answers programs' terminal queries itself, attached or not, from the presentation facts the attacher in Control sends (`worker/presentation.rs`; the latest attach takes Control); the debug attach command keeps queries from its own terminal (`query_filter.rs`). The module docs of `worker`, `create`, `connect` and `layout` describe start-up, the socket and file layout, and stale-socket handling. Tests drive the real binary in a sandboxed `XDG_*` tree (`tests/common/mod.rs`).
- `crates/neno-client-core`: the headless Client, the main test seam (Seam 1). `ssh`: russh on its statically linked aws-lc-rs backend, key files, certificates, ssh-agents, passwords (kept in memory only) and keyboard-interactive prompts (`ssh/auth.rs`), neno's own known_hosts checking (ADR 0008), and `~/.ssh/config` aliases resolved like `ssh` does (`SshConfig::resolve`, parsed by `ssh2-config`). `replica`: the Client's copy of an attached Session's terminal, kept in step with the worker's events and catch-ups. `install`: `ensure_installed` puts the Client's own Release in `${XDG_DATA_HOME:-~/.local/share}/neno/releases/<release-id>/neno-server` over one exec channel (no SFTP, ADR 0004): a shell probe, an install lock, a private staging directory, `neno-server version --sha256` checked against the expected digest, then an atomic rename. The scripts are `src/install/*.sh`; every failure is an `InstallError` with its own explanation. Build with `NENO_EMBED_SERVER=<static neno-server>` to embed one (`ServerRelease::embedded()`).
- `crates/neno-commands`: the command registry (stable IDs, ADR 0016), the `[keys]` table and key routing, and the command palette's fuzzy search and recent list. No display code; the GUI drives it with its own key events.
- `crates/neno-theme`: Themes (ADR 0015) without display or config code: the Theme model, chrome colours worked out to 4.5:1 contrast, neno's TOML Theme format and Ghostty theme files, the themes folder and name lookup. `build.rs` generates the bundled catalogue from upstream files vendored verbatim under `catalogue/upstream/` at the commits in `catalogue/catalogue.toml` (SHA-256 checked).
- `crates/neno-render`: the CPU renderer. `TerminalRenderer::render` draws a libghostty-vt `RenderState` plus the window's `UiState` into a `Frame` of `0x00RRGGBB` pixels and returns the `Damage` (only changed rows are redrawn). cosmic-text shaping, swash rasterising, the embedded JetBrainsMono Nerd Font Mono (`fonts/`), procedural box drawing/blocks/braille/Powerline. `ui` is neno's widget kit (title bar and Tabs, dialogs, list picker, banners, toasts) in a Theme's chrome colours; `ui::WindowUi` routes a window's keys and pointer events as a pure state machine (Seam 2). Golden images live in `tests/golden/`; `cargo xtask golden --update` rewrites them after an intended change (review the PNGs).
- `crates/neno-platform`: the only crate that touches winit (pinned `=0.31.0-beta.5`) and softbuffer: `run(App)`, windows, `Window::present` with damage, keys translated for libghostty-vt's key encoder, frame pacing (refresh cap on X11, none while hidden or idle). `cargo run --release -p neno-platform --example local-shell` opens a shell on a local PTY for trying the renderer and input (a developer example, not a product feature; `WAYLAND_DISPLAY=` for X11).
- `crates/neno-test-hosts`: container Hosts for tests (sshd, the unprivileged `neno-test` account, no outbound internet). Image definitions live in `tests/hosts/<distro>/`. `Host::start_with(distro, &HostOptions { podman_args, root_setup, sshd_args })` varies one Host (a tmpfs home, sshd options, config edits before sshd starts).
- `xtask`: `cargo xtask build-server`, `cargo xtask golden [--update]`, `cargo xtask ci test|static-server|hosts`. Each job in `.github/workflows/ci.yml` is one `cargo xtask ci <job>`, so run that command to check a CI job locally.
- `licenses/`: licences of statically linked native code, the embedded font and the bundled Themes, for the release notices. Add an entry whenever you link a new native library or bundle a font or Theme.
- Still to come, created by the ticket that first needs it: the `neno` binary.

Rules:

- `export CARGO_BUILD_JOBS=6` before cargo; several agents share this machine.
- `cargo test --workspace` runs without containers or a display. Container tests return early unless `NENO_CONTAINER_TESTS=1`, and need `NENO_SERVER_BIN` (a static `neno-server`); `cargo xtask ci hosts` sets both. List each container test target in `CONTAINER_TESTS` in `xtask/src/main.rs`, and end each container test's name with its distro (`..._on_almalinux_9`): CI runs `ci hosts --distro NAME` once per distro, which keeps only the tests whose names contain it. Display tests are gated by `NENO_DISPLAY_TESTS=1` (`cargo test -p neno-platform --test display` opens a window on the display in the environment). `NENO_NETWORK_TESTS=1` runs tests that fetch from the internet (`cargo test -p neno-theme --test upstream` checks the vendored Theme sources).
- C code for the musl target is compiled with `zig cc` through `tools/zig-cc-x86_64-linux-musl` (wired up in `.cargo/config.toml`).
- Name things with the glossary's terms. Link no SQLite, OpenSSL, fontconfig/FreeType, GTK or Qt (ADRs 0005, 0010, 0013, 0014).
