//! Checks every vendored upstream file against its official source at the
//! recorded commit (or in the recorded package). Needs the network, so it
//! runs only with `NENO_NETWORK_TESTS=1`, and uses `curl` and `unzip`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use neno_theme::bundled_themes;

fn enabled() -> bool {
    if std::env::var_os("NENO_NETWORK_TESTS").is_some_and(|v| v == "1") {
        return true;
    }
    eprintln!("skipped: set NENO_NETWORK_TESTS=1 to check vendored Themes against upstream");
    false
}

fn download(url: &str, to: &Path) {
    let status = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--output",
        ])
        .arg(to)
        .arg(url)
        .status()
        .expect("curl runs");
    assert!(status.success(), "downloading {url} failed");
}

#[test]
fn vendored_files_match_their_upstream_sources() {
    if !enabled() {
        return;
    }
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = std::env::temp_dir().join(format!("neno-theme-upstream-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();

    let mut files: BTreeMap<&str, (_, BTreeSet<&str>)> = BTreeMap::new();
    for bundled in bundled_themes() {
        files
            .entry(bundled.source().id)
            .or_insert_with(|| (bundled.source(), BTreeSet::new()))
            .1
            .insert(bundled.upstream_file());
    }

    let mut mismatches = Vec::new();
    for (id, (source, paths)) in files {
        let package = source.package.map(|url| {
            let path = scratch.join(format!("{id}.package"));
            download(url, &path);
            path
        });
        for path in paths {
            let upstream = match &package {
                Some(package) => {
                    let output = Command::new("unzip")
                        .arg("-p")
                        .arg(package)
                        .arg(path)
                        .output()
                        .expect("unzip runs");
                    assert!(
                        output.status.success(),
                        "{id}: {path} is not in the package"
                    );
                    output.stdout
                }
                None => {
                    let repository = source
                        .repository
                        .strip_prefix("https://github.com/")
                        .unwrap();
                    let to = scratch.join(format!("{id}.file"));
                    download(
                        &format!(
                            "https://raw.githubusercontent.com/{repository}/{}/{path}",
                            source.commit
                        ),
                        &to,
                    );
                    std::fs::read(&to).unwrap()
                }
            };
            let vendored =
                std::fs::read(crate_dir.join("catalogue/upstream").join(id).join(path)).unwrap();
            if upstream != vendored {
                mismatches.push(format!("{id}: {path}"));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(
        mismatches.is_empty(),
        "vendored files differ from upstream: {mismatches:?}"
    );
}
