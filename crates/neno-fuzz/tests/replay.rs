//! Runs every fuzz target once on each of its seeds and on each input in
//! `fuzz/regressions/<target>/` (what fuzzing caught, kept so it stays
//! fixed). This is the only part of fuzzing in `cargo test --workspace`;
//! `cargo xtask fuzz` does the fuzzing (see the `neno_fuzz` docs).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use neno_fuzz::TARGETS;

fn fuzz_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz")
}

/// Runs `inputs` through the target named `name`; the names of those that
/// panicked.
fn failures<'a>(name: &str, inputs: impl IntoIterator<Item = (String, &'a [u8])>) -> Vec<String> {
    inputs
        .into_iter()
        .filter(|(_, input)| {
            catch_unwind(AssertUnwindSafe(|| neno_fuzz::fuzz(name, input))).is_err()
        })
        .map(|(label, _)| format!("{name}: {label}"))
        .collect()
}

#[test]
fn every_target_runs_its_seeds() {
    let mut failed = Vec::new();
    for target in TARGETS {
        let seeds = (target.seeds)();
        assert!(!seeds.is_empty(), "{} has no seeds", target.name);
        failed.extend(failures(
            target.name,
            seeds
                .iter()
                .enumerate()
                .map(|(n, seed)| (format!("seed {n}"), &seed[..])),
        ));
    }
    assert!(failed.is_empty(), "seeds that fail: {failed:#?}");
}

#[test]
fn every_regression_input_still_passes() {
    let Ok(folders) = std::fs::read_dir(fuzz_dir().join("regressions")) else {
        return;
    };
    let mut failed = Vec::new();
    for folder in folders {
        let folder = folder.unwrap().path();
        let name = folder.file_name().unwrap().to_str().unwrap().to_owned();
        assert!(
            neno_fuzz::target(&name).is_some(),
            "fuzz/regressions/{name} is named after no fuzz target"
        );
        let mut inputs = Vec::new();
        for file in std::fs::read_dir(&folder).unwrap() {
            let path = file.unwrap().path();
            let label = path.file_name().unwrap().to_string_lossy().into_owned();
            inputs.push((label, std::fs::read(&path).unwrap()));
        }
        failed.extend(failures(
            &name,
            inputs
                .iter()
                .map(|(label, input)| (label.clone(), &input[..])),
        ));
    }
    assert!(
        failed.is_empty(),
        "regression inputs that fail: {failed:#?}"
    );
}

/// Every target has its fuzz binary in `fuzz/`, and every binary there is
/// a target.
#[test]
fn the_fuzz_project_has_a_binary_per_target() {
    let manifest = std::fs::read_to_string(fuzz_dir().join("Cargo.toml")).unwrap();
    let mut binaries: Vec<String> = Vec::new();
    for file in std::fs::read_dir(fuzz_dir().join("fuzz_targets")).unwrap() {
        let path = file.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let source = std::fs::read_to_string(&path).unwrap();
        assert!(
            source.contains(&format!("neno_fuzz::fuzz(\"{name}\", data)")),
            "{} doesn't run the target {name:?}",
            path.display()
        );
        assert!(
            manifest.contains(&format!(
                "name = \"{name}\"\npath = \"fuzz_targets/{name}.rs\""
            )),
            "fuzz/Cargo.toml has no [[bin]] for {name}"
        );
        binaries.push(name);
    }
    binaries.sort();
    let mut names: Vec<String> = TARGETS.iter().map(|t| t.name.to_owned()).collect();
    names.sort();
    assert_eq!(
        binaries, names,
        "fuzz/fuzz_targets/ and neno_fuzz::TARGETS differ"
    );
}
