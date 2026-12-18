//! winit is neno-platform's alone (the only crate that touches winit),
//! pinned to the exact beta it was verified with, and built without
//! `wayland-csd-adwaita` (neno draws its own title bar; ADRs 0010, 0015):
//! read from the workspace's manifests and `Cargo.lock`, so a change to any
//! manifest or the lock file is caught. Reading the files themselves needs
//! no registry and no network (`cargo metadata --offline` needs every
//! package of every platform downloaded).

use std::fs;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

const WINIT: &str = "=0.31.0-beta.5";
const WINIT_VERSION: &str = "0.31.0-beta.5";

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_toml(path: &Path) -> Table {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.parse()
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The workspace members' manifests, from the root manifest's `members`
/// (a path, or a directory followed by `/*`).
fn member_manifests(root: &Table) -> Vec<PathBuf> {
    let members = root["workspace"]["members"].as_array().unwrap();
    let mut manifests = Vec::new();
    for member in members {
        let member = member.as_str().unwrap();
        if let Some(dir) = member.strip_suffix("/*") {
            for entry in fs::read_dir(workspace().join(dir)).unwrap() {
                let manifest = entry.unwrap().path().join("Cargo.toml");
                if manifest.is_file() {
                    manifests.push(manifest);
                }
            }
        } else {
            assert!(!member.contains('*'), "unexpected member pattern {member}");
            manifests.push(workspace().join(member).join("Cargo.toml"));
        }
    }
    manifests.sort();
    manifests
}

/// Every dependency table of a manifest: `[dependencies]`,
/// `[dev-dependencies]`, `[build-dependencies]` and their `[target.*]`
/// forms.
fn dependency_tables(manifest: &Table) -> Vec<&Table> {
    const KINDS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
    let mut tables: Vec<&Table> = KINDS
        .iter()
        .filter_map(|kind| manifest.get(*kind).and_then(Value::as_table))
        .collect();
    if let Some(targets) = manifest.get("target").and_then(Value::as_table) {
        for target in targets.values() {
            tables.extend(
                KINDS
                    .iter()
                    .filter_map(|kind| target.get(*kind).and_then(Value::as_table)),
            );
        }
    }
    tables
}

/// The dependency named `winit` in `table`, under its own name or renamed
/// (`package = "winit"`).
fn winit_in(table: &Table) -> Option<(&str, &Value)> {
    table.iter().find_map(|(key, value)| {
        let package = value.get("package").and_then(Value::as_str).unwrap_or(key);
        (package == "winit").then_some((key.as_str(), value))
    })
}

#[test]
fn winit_is_neno_platforms_alone_pinned_and_without_adwaita() {
    let root = read_toml(&workspace().join("Cargo.toml"));

    // The workspace doesn't declare winit for its members to inherit.
    if let Some(shared) = root
        .get("workspace")
        .and_then(|w| w.get("dependencies"))
        .and_then(Value::as_table)
    {
        assert!(
            winit_in(shared).is_none(),
            "[workspace.dependencies] names winit"
        );
    }

    // Only neno-platform's manifest names winit, with the exact pin and
    // without default features (which would bring adwaita).
    let mut found = false;
    for path in member_manifests(&root) {
        let manifest = read_toml(&path);
        let name = manifest["package"]["name"].as_str().unwrap();
        for table in dependency_tables(&manifest) {
            let Some((key, winit)) = winit_in(table) else {
                continue;
            };
            assert_eq!(name, "neno-platform", "{name} depends on winit");
            let winit = winit.as_table().unwrap_or_else(|| {
                panic!("{key}: give winit as a table, without default features")
            });
            assert_eq!(winit.get("version").and_then(Value::as_str), Some(WINIT));
            assert_eq!(
                winit.get("default-features").and_then(Value::as_bool),
                Some(false)
            );
            let features = winit
                .get("features")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            assert!(
                !features
                    .iter()
                    .any(|f| f.as_str() == Some("wayland-csd-adwaita")),
                "{features:?}"
            );
            found = true;
        }
    }
    assert!(found, "neno-platform no longer depends on winit");

    // In the lock file (every platform's packages), nothing but
    // neno-platform reaches for winit (winit's own crates aside), every
    // winit crate is that version, and nothing of adwaita is there: a
    // feature that brought it would put sctk-adwaita in the lock.
    let lock = read_toml(&workspace().join("Cargo.lock"));
    let mut dependents = Vec::new();
    for package in lock["package"].as_array().unwrap() {
        let name = package["name"].as_str().unwrap();
        assert!(!name.contains("adwaita"), "{name} is in the build");
        if name.starts_with("winit") {
            assert_eq!(package["version"].as_str(), Some(WINIT_VERSION), "{name}");
            continue;
        }
        let dependencies = package
            .get("dependencies")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        // Each entry is "name", "name version" or "name version (source)".
        if dependencies.iter().any(|d| {
            d.as_str()
                .and_then(|d| d.split(' ').next())
                .is_some_and(|d| d.starts_with("winit"))
        }) {
            dependents.push(name.to_owned());
        }
    }
    assert_eq!(dependents, ["neno-platform"]);
}
