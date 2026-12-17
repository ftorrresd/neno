//! `cargo xtask fuzz` and `cargo xtask ci fuzz`: run the fuzz targets of
//! `crates/neno-fuzz` with libFuzzer, through the cargo-fuzz project in
//! `fuzz/`, each for a bounded time.
//!
//! The targets are built with the pinned stable Rust and no sanitizer
//! (`cargo fuzz -s none`), so no nightly Rust is needed. Only neno-vt has
//! unsafe code and AddressSanitizer doesn't instrument the Zig-built
//! libghostty-vt; under ASan the `terminal` target's memory grew past
//! libFuzzer's 2 GiB limit within a minute while its live heap stayed near
//! 25 MB. Debug assertions and overflow checks stay on.
//!
//! Each target starts from its seeds (written by `neno-fuzz`'s `fuzz-seeds`
//! into `target/fuzz/corpus/<target>/`, where the corpus grows between local
//! runs) and from `fuzz/regressions/<target>/`. A failing input lands in
//! `fuzz/artifacts/<target>/`.

use std::path::Path;
use std::process::Command;

use crate::{cargo, option_value, run, target_dir, workspace_root};

/// The cargo-fuzz release `ci fuzz` installs when it's missing.
const CARGO_FUZZ_VERSION: &str = "0.13.2";

/// How long each target runs unless `--seconds` says otherwise.
const DEFAULT_SECONDS: u64 = 60;

/// libFuzzer's options for every run besides the time: an input that takes
/// over 10 s counts as a hang, and the process may use 2 GiB.
const LIBFUZZER_OPTIONS: [&str; 2] = ["-timeout=10", "-rss_limit_mb=2048"];

/// `[--seconds N] [TARGET...]`: runs the named targets (all by default).
pub fn fuzz(args: &[&str]) -> Result<(), String> {
    let seconds = seconds(args)?;
    let names: Vec<&str> = args
        .iter()
        .enumerate()
        .filter(|&(n, arg)| *arg != "--seconds" && (n == 0 || args[n - 1] != "--seconds"))
        .map(|(_, arg)| *arg)
        .collect();
    let all = targets()?;
    for name in &names {
        if !all.iter().any(|target| target == name) {
            return Err(format!(
                "no fuzz target {name:?}; the targets are {}",
                all.join(", ")
            ));
        }
    }
    let names: Vec<String> = if names.is_empty() {
        all
    } else {
        names.iter().map(|name| (*name).to_owned()).collect()
    };
    run_targets(&names, seconds)
}

/// `[--seconds N]`: every target, as the CI job `fuzz` runs them.
pub fn ci_fuzz(args: &[&str]) -> Result<(), String> {
    run_targets(&targets()?, seconds(args)?)
}

fn seconds(args: &[&str]) -> Result<u64, String> {
    match option_value(args, "--seconds").first() {
        None => Ok(DEFAULT_SECONDS),
        Some(value) => value
            .parse()
            .ok()
            .filter(|&seconds| seconds > 0)
            .ok_or_else(|| format!("--seconds {value}: not a number of seconds")),
    }
}

/// The targets: the binaries in `fuzz/fuzz_targets/` (`neno-fuzz`'s replay
/// test keeps them in step with its list).
fn targets() -> Result<Vec<String>, String> {
    let dir = workspace_root().join("fuzz/fuzz_targets");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension()? != "rs" {
                return None;
            }
            Some(path.file_stem()?.to_str()?.to_owned())
        })
        .collect();
    names.sort();
    Ok(names)
}

fn run_targets(names: &[String], seconds: u64) -> Result<(), String> {
    ensure_cargo_fuzz()?;
    let fuzz_target_dir = target_dir().join("fuzz");
    let mut build = cargo_fuzz("build", &fuzz_target_dir);
    run(&mut build)?;

    let corpus = fuzz_target_dir.join("corpus");
    let mut seeds = cargo();
    seeds
        .args([
            "run",
            "--quiet",
            "--package",
            "neno-fuzz",
            "--bin",
            "fuzz-seeds",
            "--",
        ])
        .arg(&corpus)
        .args(names);
    run(&mut seeds)?;

    let mut failed = Vec::new();
    for name in names {
        let mut command = cargo_fuzz("run", &fuzz_target_dir);
        command.arg(name).arg(corpus.join(name));
        let regressions = workspace_root().join("fuzz/regressions").join(name);
        if regressions.is_dir() {
            command.arg(regressions);
        }
        command
            .arg("--")
            .arg(format!("-max_total_time={seconds}"))
            .args(LIBFUZZER_OPTIONS);
        if let Err(error) = run(&mut command) {
            eprintln!("xtask: {error}");
            failed.push(name.as_str());
        }
    }
    if failed.is_empty() {
        println!(
            "fuzzing: {} target(s), {seconds} s each, found nothing",
            names.len()
        );
        Ok(())
    } else {
        Err(format!(
            "fuzz target(s) failed: {}. The inputs are in fuzz/artifacts/<target>/: \
             copy each to fuzz/regressions/<target>/ under a name that says what it \
             caught, fix the bug, and add a unit test next to the fix (see crates/neno-fuzz)",
            failed.join(", ")
        ))
    }
}

/// `cargo fuzz <subcommand>` on the project in `fuzz/`, without a
/// sanitizer, building into `target_dir`.
fn cargo_fuzz(subcommand: &str, target_dir: &Path) -> Command {
    let mut command = cargo();
    command
        .args([
            "fuzz",
            subcommand,
            "--sanitizer",
            "none",
            "--fuzz-dir",
            "fuzz",
        ])
        .arg("--target-dir")
        .arg(target_dir);
    command
}

/// Installs cargo-fuzz unless this version is there.
fn ensure_cargo_fuzz() -> Result<(), String> {
    let installed = cargo()
        .args(["fuzz", "--version"])
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains(CARGO_FUZZ_VERSION)
        });
    if installed {
        return Ok(());
    }
    run(cargo().args([
        "install",
        "cargo-fuzz",
        "--locked",
        "--version",
        CARGO_FUZZ_VERSION,
    ]))
}
