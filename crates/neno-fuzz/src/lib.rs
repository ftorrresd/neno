//! neno's fuzz targets: the code that reads untrusted or corruptible input,
//! driven with arbitrary bytes, so that malformed frames, damaged state
//! files or odd config can't crash neno.
//!
//! Each target is a function from bytes to nothing, listed in [`TARGETS`]
//! with the seeds it starts from. A target fails by panicking: when the code
//! under test crashes, or when a property the target checks (a round trip,
//! a replica that agrees with the worker) doesn't hold.
//!
//! Two things run the targets:
//!
//! - libFuzzer, through the cargo-fuzz project in `fuzz/` at the repo root
//!   (one `fuzz/fuzz_targets/<name>.rs` per target). `cargo xtask fuzz`
//!   runs it locally and `cargo xtask ci fuzz` runs every target for a
//!   bounded time in CI (the xtask's `fuzz` module says how it's built).
//! - `tests/replay.rs`, part of `cargo test --workspace`, which runs every
//!   target's seeds and every input in `fuzz/regressions/<name>/` once.
//!
//! # When a target fails
//!
//! libFuzzer saves the input in `fuzz/artifacts/<name>/`. Copy it to
//! `fuzz/regressions/<name>/` under a name that says what it caught, fix the
//! bug, and add a unit test next to the fix. The replay test then keeps the
//! input passing.
//!
//! # Adding a target
//!
//! Write a module with `run(&[u8])` and `seeds()`, add it to [`TARGETS`],
//! and add `fuzz/fuzz_targets/<name>.rs` and its `[[bin]]` in
//! `fuzz/Cargo.toml` (the replay test checks that they agree).

mod config;
mod frames;
mod input;
mod journal;
mod mux_frames;
mod mux_greeting;
mod repair;
mod saved_dir;
mod scratch;
mod snapshot_file;
mod terminal;
mod theme;
mod workspace;

/// A fuzz target.
pub struct Target {
    /// Its name: the name of its fuzz binary and of its folders under
    /// `fuzz/`.
    pub name: &'static str,
    /// What it covers.
    pub about: &'static str,
    /// Runs one input.
    pub run: fn(&[u8]),
    /// Inputs to start from: valid ones of every kind the target reads.
    pub seeds: fn() -> Vec<Vec<u8>>,
}

/// Every fuzz target.
pub const TARGETS: &[Target] = &[
    Target {
        name: "frames",
        about: "a byte stream of protocol frames, read like a Client reads the bridge, fed to a replica",
        run: frames::run,
        seeds: frames::seeds,
    },
    Target {
        name: "mux_frames",
        about: "a byte stream of a Client's mux frames, read and checked like neno-server mux reads them",
        run: mux_frames::run,
        seeds: mux_frames::seeds,
    },
    Target {
        name: "mux_greeting",
        about: "what a user's ssh prints first, login scripts' noise then the mux's preamble and hello, read like the Client reads it",
        run: mux_greeting::run,
        seeds: mux_greeting::seeds,
    },
    Target {
        name: "journal",
        about: "a journal file, cut short or damaged, parsed and replayed",
        run: journal::run,
        seeds: journal::seeds,
    },
    Target {
        name: "snapshot_file",
        about: "a snapshot file, and the libghostty-vt snapshot inside it",
        run: snapshot_file::run,
        seeds: snapshot_file::seeds,
    },
    Target {
        name: "saved_dir",
        about: "a Session directory of snapshots and journals, read like Recovery and export read it",
        run: saved_dir::run,
        seeds: saved_dir::seeds,
    },
    Target {
        name: "terminal",
        about: "a shell's output fed to the worker's terminal, with snapshots for a replica",
        run: terminal::run,
        seeds: terminal::seeds,
    },
    Target {
        name: "config",
        about: "the config file, checked and edited",
        run: config::run,
        seeds: config::seeds,
    },
    Target {
        name: "workspace",
        about: "the Workspace state file",
        run: workspace::run,
        seeds: workspace::seeds,
    },
    Target {
        name: "theme",
        about: "Theme files in neno's TOML format and Ghostty's",
        run: theme::run,
        seeds: theme::seeds,
    },
];

/// The target named `name`.
pub fn target(name: &str) -> Option<&'static Target> {
    TARGETS.iter().find(|target| target.name == name)
}

/// Runs the target named `name` on one input: what each fuzz binary does.
pub fn fuzz(name: &str, data: &[u8]) {
    let target = target(name).unwrap_or_else(|| panic!("no fuzz target {name:?}"));
    (target.run)(data);
}

/// Writes every seed of each target into `<dir>/<target>/`, for libFuzzer
/// to start from.
pub fn write_seeds(dir: &std::path::Path, targets: &[&Target]) -> std::io::Result<()> {
    for target in targets {
        let folder = dir.join(target.name);
        std::fs::create_dir_all(&folder)?;
        for (n, seed) in (target.seeds)().iter().enumerate() {
            std::fs::write(folder.join(format!("seed-{n:03}")), seed)?;
        }
    }
    Ok(())
}
