//! There is no SQLite anywhere in neno (ADRs 0005 and 0013): no crate in
//! the workspace's lock file is a SQLite binding or a SQLite build.

#[test]
fn no_crate_in_the_workspace_is_sqlite() {
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock"))
        .expect("the workspace's Cargo.lock");
    let packages: Vec<&str> = lock
        .lines()
        .filter_map(|line| line.strip_prefix("name = \""))
        .filter_map(|rest| rest.strip_suffix('"'))
        .collect();
    assert!(packages.contains(&"neno"), "Cargo.lock lists the packages");

    let sqlite: Vec<&str> = packages
        .into_iter()
        .filter(|name| name.to_ascii_lowercase().contains("sqlite"))
        .collect();
    assert!(sqlite.is_empty(), "SQLite crates in Cargo.lock: {sqlite:?}");
}
