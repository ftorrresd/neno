//! `fuzz-seeds DIR [TARGET...]`: writes the seeds of the fuzz targets (all
//! of them, or those named) into `DIR/<target>/`, where `cargo xtask fuzz`
//! points libFuzzer.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(dir) = args.next().map(PathBuf::from) else {
        eprintln!("usage: fuzz-seeds DIR [TARGET...]");
        return ExitCode::FAILURE;
    };
    let names: Vec<String> = args.collect();
    let mut targets = Vec::new();
    for name in &names {
        match neno_fuzz::target(name) {
            Some(target) => targets.push(target),
            None => {
                eprintln!("fuzz-seeds: no fuzz target {name:?}");
                return ExitCode::FAILURE;
            }
        }
    }
    if names.is_empty() {
        targets.extend(neno_fuzz::TARGETS.iter());
    }
    match neno_fuzz::write_seeds(&dir, &targets) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("fuzz-seeds: {}: {error}", dir.display());
            ExitCode::FAILURE
        }
    }
}
