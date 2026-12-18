//! winit is neno-platform's alone (the only crate that touches winit),
//! pinned to the exact beta it was verified with, and built without
//! `wayland-csd-adwaita` (neno draws its own title bar; ADRs 0010, 0015):
//! read from `cargo metadata`, so a change to any manifest or the lock
//! file is caught.

use std::collections::BTreeMap;
use std::process::Command;

use serde_json::Value;

const WINIT: &str = "=0.31.0-beta.5";

fn metadata() -> Value {
    let workspace = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let output = Command::new(env!("CARGO"))
        .current_dir(workspace)
        .args(["metadata", "--format-version", "1", "--locked", "--offline"])
        .output()
        .expect("running cargo metadata");
    assert!(
        output.status.success(),
        "cargo metadata: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn winit_is_neno_platforms_alone_pinned_and_without_adwaita() {
    let metadata = metadata();
    let packages: BTreeMap<&str, &Value> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["id"].as_str().unwrap(), p))
        .collect();
    let name = |id: &str| packages[id]["name"].as_str().unwrap().to_owned();
    let members: Vec<&str> = metadata["workspace_members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap())
        .collect();

    // Only neno-platform's manifest names winit, with the exact pin and
    // without default features (which would bring adwaita).
    for id in &members {
        for dependency in packages[id]["dependencies"].as_array().unwrap() {
            if dependency["name"] != "winit" {
                continue;
            }
            assert_eq!(name(id), "neno-platform", "{} depends on winit", name(id));
            assert_eq!(dependency["req"], WINIT);
            assert_eq!(dependency["uses_default_features"], false);
            let features = dependency["features"].as_array().unwrap();
            assert!(
                !features.iter().any(|f| f == "wayland-csd-adwaita"),
                "{features:?}"
            );
        }
    }

    // In the resolved graph, nothing but neno-platform reaches for winit
    // (winit's own crates aside), and it is that version.
    let mut dependents = Vec::new();
    for node in metadata["resolve"]["nodes"].as_array().unwrap() {
        let id = node["id"].as_str().unwrap();
        let node_name = name(id);
        if node_name.starts_with("winit") {
            assert_eq!(packages[id]["version"], "0.31.0-beta.5", "{node_name}");
            let features = node["features"].as_array().unwrap();
            assert!(
                !features
                    .iter()
                    .any(|f| f.as_str().unwrap().contains("adwaita")),
                "{node_name} is built with {features:?}"
            );
            continue;
        }
        assert!(
            !node_name.contains("adwaita"),
            "{node_name} is in the build"
        );
        for dependency in node["deps"].as_array().unwrap() {
            if name(dependency["pkg"].as_str().unwrap()).starts_with("winit") {
                dependents.push(node_name.clone());
            }
        }
    }
    dependents.dedup();
    assert_eq!(dependents, ["neno-platform"]);
}
