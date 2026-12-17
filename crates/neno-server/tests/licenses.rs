//! `neno-server licenses` prints the licence notices (spec, story 128).
//! Release builds carry the release's LICENSES file (`NENO_LICENSES` at
//! build time, set by `cargo xtask package`); other builds say what they
//! are licensed under and where the notices are.

use std::process::Command;

#[test]
fn licenses_prints_the_notices_built_in() {
    let output = Command::new(env!("CARGO_BIN_EXE_neno-server"))
        .arg("licenses")
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8(output.stdout).unwrap();
    match option_env!("NENO_LICENSES").filter(|path| !path.is_empty()) {
        Some(path) => assert_eq!(printed, std::fs::read_to_string(path).unwrap()),
        None => {
            assert!(
                printed.contains("MIT License or the Apache License"),
                "{printed}"
            );
            assert!(printed.contains("cargo xtask package"), "{printed}");
        }
    }
}
