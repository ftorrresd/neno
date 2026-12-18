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

    assert_eq!(field(&fields, "version"), env!("CARGO_PKG_VERSION"));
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
        None => assert_eq!(release_id, concat!(env!("CARGO_PKG_VERSION"), "-dev")),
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

/// What `sha256sum` says about `path`, as an independent check.
fn sha256sum(path: &str) -> String {
    let output = Command::new("sha256sum")
        .arg(path)
        .output()
        .expect("run sha256sum");
    assert!(output.status.success(), "sha256sum failed: {output:?}");
    String::from_utf8(output.stdout)
        .expect("UTF-8 output")
        .split_whitespace()
        .next()
        .expect("a digest")
        .to_owned()
}

#[test]
fn version_sha256_adds_the_digest_of_the_running_binary() {
    let binary = env!("CARGO_BIN_EXE_neno-server");
    let output = Command::new(binary)
        .args(["version", "--sha256"])
        .output()
        .expect("run neno-server");
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).expect("UTF-8 output");
    let lines: Vec<&str> = text.lines().collect();

    // The identity first, unchanged, then the digest.
    let plain = Command::new(binary).arg("version").output().unwrap().stdout;
    assert!(text.starts_with(std::str::from_utf8(&plain).unwrap()));
    assert_eq!(
        lines.last().copied(),
        Some(format!("sha256: {}", sha256sum(binary)).as_str())
    );
}
