//! `neno-server version` prints the Release identity.

use std::process::Command;

fn version_fields() -> Vec<(String, String)> {
    let output = Command::new(env!("CARGO_BIN_EXE_neno-server"))
        .arg("version")
        .output()
        .expect("run neno-server");
    assert!(
        output.status.success(),
        "neno-server version failed: {output:?}"
    );
    String::from_utf8(output.stdout)
        .expect("UTF-8 output")
        .lines()
        .map(|line| {
            let (key, value) = line.split_once(": ").expect("a `key: value` line");
            (key.to_owned(), value.to_owned())
        })
        .collect()
}

fn field(fields: &[(String, String)], key: &str) -> String {
    fields
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .unwrap_or_else(|| panic!("no `{key}` in {fields:?}"))
}

#[test]
fn version_prints_the_release_identity_fields_in_order() {
    let keys: Vec<String> = version_fields().into_iter().map(|(k, _)| k).collect();

    assert_eq!(
        keys,
        [
            "version",
            "release-id",
            "protocol-revision",
            "snapshot-format",
            "target"
        ]
    );
}

#[test]
fn version_names_the_release_and_what_it_speaks() {
    let fields = version_fields();

    assert_eq!(field(&fields, "version"), "0.1.0");
    assert_eq!(field(&fields, "protocol-revision"), "1");
    assert_eq!(
        field(&fields, "snapshot-format"),
        "ghostty-vt-1.1.0/snapshot-v1"
    );
}

#[test]
fn a_build_without_a_release_id_is_a_dev_release() {
    let release_id = field(&version_fields(), "release-id");

    match option_env!("NENO_RELEASE_ID") {
        Some(id) => assert_eq!(release_id, id),
        None => assert_eq!(release_id, "0.1.0-dev"),
    }
}

#[test]
fn version_names_the_target_it_was_built_for() {
    let target = field(&version_fields(), "target");

    // Tests run on the host; the shipped build is x86_64-unknown-linux-musl.
    assert_eq!(
        target,
        format!("{}-unknown-linux-{}", std::env::consts::ARCH, target_env())
    );
}

fn target_env() -> &'static str {
    if cfg!(target_env = "musl") {
        "musl"
    } else {
        "gnu"
    }
}
