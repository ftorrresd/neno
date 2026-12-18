//! The compatibility matrix (ADR 0009): this tree's Client
//! against the oldest and the newest `neno-server` Release it supports,
//! each built from its release tag.

//!
//! `cargo xtask ci compat` runs the container tests of Releases side by
//! side ([`COMPAT_TESTS`]: the Update prompt's decisions, Move, Recovery
//! onto the newest Release, plain-terminal-output sync and the labels an
//! older Client gives newer Sessions) once for each older Release in the
//! [`plan`], with that Release as `NENO_OLDER_SERVER_BIN` and this tree's
//! as `NENO_SERVER_BIN`. A Release from a tag also runs its own tree's
//! older-Client test against this tree's Release, so the older Client
//! there is that release's real code.
//!
//! Release tags are `v<version>` (see [`release_id_of_tag`]); each is
//! built once from `git archive` into `target/compat/<release-id>/`, by
//! its own tree's `cargo xtask build-server`, under its own
//! `rust-toolchain.toml`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use neno_proto::release::compare;

use super::{
    OLDER_RELEASE_ID, OLDER_SNAPSHOT_FORMAT, build_server, build_server_claiming, option_value,
    run, run_container_tests, target_dir, workspace_root,
};

/// The container test targets the matrix runs: (package, test).
pub const COMPAT_TESTS: &[(&str, &str)] = &[
    ("neno-client-core", "releases"),
    // The same in a window: prompts, menus and the palette.
    ("neno", "releases_hosts"),
];

/// The test, in a release tag's tree, of its older Client beside a newer
/// Release; each per-distro test's name ends with `_on_<distro>`.
const OLDER_CLIENT_TEST: &str = "an_older_client_uses_its_own_release";

/// Where the Client declares the oldest Release it supports.
const FLOOR_SOURCE: &str = "crates/neno-client-core/src/releases/mod.rs";

/// A git tag `v<MAJOR>.<MINOR>.<PATCH>[-pre][+build]` is a release tag;
/// its Release ID is the tag without the `v`.
pub fn release_id_of_tag(tag: &str) -> Option<String> {
    let id = tag.strip_prefix('v')?;
    let allowed = |c: char| c.is_ascii_alphanumeric() || "._+-".contains(c);
    if id.is_empty() || id.len() > 64 || !id.chars().all(allowed) {
        return None;
    }
    let core = id.split(['-', '+']).next()?;
    let numbers: Vec<&str> = core.split('.').collect();
    let numeric = |n: &&str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    (numbers.len() == 3 && numbers.iter().all(numeric)).then(|| id.to_owned())
}

/// An older Release the Client is tested against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Older {
    /// The current tree built with an older identity (and another snapshot
    /// format): the only pair whose snapshot formats differ until a
    /// release moves to another libghostty-vt, so it always runs.
    Tree,
    /// A Release built from a git revision (its release tag).
    Tag {
        revision: String,
        release_id: String,
    },
}

/// What the matrix runs, and the release tags it leaves out with why.
#[derive(Debug, PartialEq, Eq)]
pub struct Matrix {
    pub older: Vec<Older>,
    pub skipped: Vec<(String, String)>,
}

/// The matrix for a Client whose own Release is `own` and whose floor is
/// `floor`, given the release tags as (revision, Release ID).
pub fn plan(tags: &[(String, String)], own: &str, floor: &str) -> Matrix {
    let mut sorted: Vec<&(String, String)> = tags.iter().collect();
    sorted.sort_by(|a, b| compare(&a.1, &b.1));
    let mut supported = Vec::new();
    let mut skipped = Vec::new();
    for (revision, id) in sorted {
        if compare(id, floor).is_lt() {
            skipped.push((
                revision.clone(),
                format!("below the Client's floor {floor}"),
            ));
        } else if !compare(id, own).is_lt() {
            skipped.push((
                revision.clone(),
                format!("not older than the Client's {own}"),
            ));
        } else {
            supported.push(Older::Tag {
                revision: revision.clone(),
                release_id: id.clone(),
            });
        }
    }
    let mut older = vec![Older::Tree];
    older.extend(supported.first().cloned());
    if supported.len() > 1 {
        older.extend(supported.last().cloned());
    }
    Matrix { older, skipped }
}

/// `cargo xtask ci compat [--server-bin PATH] [--older-server-bin PATH]
/// [--release REVISION=ID]... [--distro NAME]...`. `--release` replaces the
/// release tags (to try a revision as a Release); `--older-server-bin` is
/// the current tree's older build, if already built.
pub fn ci_compat(args: &[&str]) -> Result<(), String> {
    let server = match option_value(args, "--server-bin").first() {
        Some(path) => PathBuf::from(path),
        None => build_server(None)?,
    };
    let server = executable(&server)?;
    let own = release_id_of_binary(&server)?;
    let floor = floor(
        &fs::read_to_string(workspace_root().join(FLOOR_SOURCE))
            .map_err(|e| format!("{FLOOR_SOURCE}: {e}"))?,
    )
    .ok_or_else(|| format!("{FLOOR_SOURCE} declares no OLDEST_SUPPORTED_SERVER"))?;
    let releases = option_value(args, "--release");
    let tags = if releases.is_empty() {
        release_tags(&workspace_root())?
    } else {
        releases
            .iter()
            .map(|pair| {
                pair.split_once('=')
                    .map(|(rev, id)| (rev.to_owned(), id.to_owned()))
                    .ok_or_else(|| format!("--release {pair}: expected REVISION=ID"))
            })
            .collect::<Result<_, _>>()?
    };
    let matrix = plan(&tags, &own, &floor);
    eprintln!("xtask: compatibility matrix for the Client of {own} (oldest supported: {floor}):");
    for older in &matrix.older {
        match older {
            Older::Tree => eprintln!("  {OLDER_RELEASE_ID} (this tree, another identity)"),
            Older::Tag {
                revision,
                release_id,
            } => eprintln!("  {release_id} (from {revision})"),
        }
    }
    for (revision, why) in &matrix.skipped {
        eprintln!("  not {revision}: {why}");
    }
    let distros = option_value(args, "--distro");
    for older in &matrix.older {
        match older {
            Older::Tree => {
                let bin = match option_value(args, "--older-server-bin").first() {
                    Some(path) => PathBuf::from(path),
                    None => {
                        build_server_claiming(Some(OLDER_RELEASE_ID), Some(OLDER_SNAPSHOT_FORMAT))?
                    }
                };
                let bin = executable(&bin)?;
                run_container_tests(COMPAT_TESTS, &server, Some(&bin), &distros)?;
            }
            Older::Tag {
                revision,
                release_id,
            } => {
                let (tree, bin) = build_tag(
                    &workspace_root(),
                    &target_dir().join("compat"),
                    revision,
                    release_id,
                )?;
                run_container_tests(COMPAT_TESTS, &server, Some(&bin), &distros)?;
                // The release's own older Client against this tree's Release.
                let mut command = tree_command(&tree);
                command
                    .args([
                        "test",
                        "--package",
                        "neno-client-core",
                        "--test",
                        "releases",
                    ])
                    .arg("--")
                    .env("NENO_CONTAINER_TESTS", "1")
                    .env("NENO_SERVER_BIN", &server)
                    .env("NENO_OLDER_SERVER_BIN", &bin);
                if distros.is_empty() {
                    command.arg(OLDER_CLIENT_TEST);
                }
                for distro in &distros {
                    command.arg(format!(
                        "{OLDER_CLIENT_TEST}_on_{}",
                        distro.replace(['-', '.'], "_")
                    ));
                }
                run(&mut command)?;
            }
        }
    }
    Ok(())
}

/// The Client's floor: `OLDEST_SUPPORTED_SERVER` in its source.
fn floor(source: &str) -> Option<String> {
    source.lines().find_map(|line| {
        let rest = line
            .trim()
            .strip_prefix("pub const OLDEST_SUPPORTED_SERVER: &str = \"")?;
        Some(rest.split_once('"')?.0.to_owned())
    })
}

/// The release tags of the repository `repo`, as (tag, Release ID).
fn release_tags(repo: &Path) -> Result<Vec<(String, String)>, String> {
    let output = Command::new("git")
        .current_dir(repo)
        .args(["tag", "--list", "v*"])
        .output()
        .map_err(|e| format!("running git tag: {e}"))?;
    if !output.status.success() {
        return Err(format!("git tag --list failed: {}", output.status));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|tag| Some((tag.to_owned(), release_id_of_tag(tag)?)))
        .collect())
}

/// The Release ID a `neno-server` binary reports.
fn release_id_of_binary(bin: &Path) -> Result<String, String> {
    let output = Command::new(bin)
        .arg("version")
        .output()
        .map_err(|e| format!("running {}: {e}", bin.display()))?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("release-id: "))
        .map(str::to_owned)
        .ok_or_else(|| format!("{} version printed no release-id", bin.display()))
}

/// `path`, absolute and executable (a downloaded CI artifact loses its
/// mode).
fn executable(path: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let path = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mode = fs::metadata(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .permissions()
        .mode();
    if mode & 0o111 != 0o111 {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode | 0o755))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(path)
}

/// Builds `neno-server` from `revision` of the repository `repo` as
/// Release `release_id` into `compat_dir/<release_id>/` (`target/compat`),
/// unless it already is: returns the tree and the binary.
fn build_tag(
    repo: &Path,
    compat_dir: &Path,
    revision: &str,
    release_id: &str,
) -> Result<(PathBuf, PathBuf), String> {
    let commit = git_output(
        repo,
        &["rev-parse", "--verify", &format!("{revision}^{{commit}}")],
    )?;
    let dir = compat_dir.join(release_id);
    let tree = dir.join("src");
    let bin = dir.join("neno-server");
    let stamp = dir.join("commit");
    let built_from = fs::read_to_string(&stamp).unwrap_or_default();
    if built_from.trim() != commit {
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        fs::create_dir_all(&tree).map_err(|e| format!("{}: {e}", tree.display()))?;
        extract(repo, &commit, &tree)?;
        fs::write(&stamp, &commit).map_err(|e| format!("{}: {e}", stamp.display()))?;
    }
    if bin.exists() && release_id_of_binary(&bin).is_ok_and(|id| id == release_id) {
        eprintln!("xtask: reusing {} ({revision})", bin.display());
        return Ok((tree, executable(&bin)?));
    }
    let mut command = tree_command(&tree);
    command
        .args(["xtask", "build-server", "--release-id", release_id])
        .stdout(Stdio::piped());
    eprintln!("xtask: running {command:?} in {}", tree.display());
    let output = command
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("building {revision}: {e}"))?;
    if !output.status.success() {
        return Err(format!("building {revision} failed: {}", output.status));
    }
    let built = String::from_utf8_lossy(&output.stdout)
        .lines()
        .last()
        .map(|line| tree.join(line.trim()))
        .ok_or_else(|| format!("building {revision} printed no path"))?;
    fs::copy(&built, &bin).map_err(|e| format!("{}: {e}", built.display()))?;
    let id = release_id_of_binary(&bin)?;
    if id != release_id {
        return Err(format!("{revision} built Release {id}, not {release_id}"));
    }
    Ok((tree, executable(&bin)?))
}

/// A `cargo` command in another tree: under that tree's own toolchain
/// file and target directory, with nothing of this build's settings.
fn tree_command(tree: &Path) -> Command {
    let mut command = Command::new("cargo");
    command.current_dir(tree);
    for name in [
        "RUSTUP_TOOLCHAIN",
        "CARGO",
        "CARGO_TARGET_DIR",
        "RUSTC",
        "RUSTDOC",
        "NENO_RELEASE_ID",
        "NENO_TEST_SNAPSHOT_FORMAT",
        "NENO_EMBED_SERVER",
    ] {
        command.env_remove(name);
    }
    command
}

/// Writes `commit`'s files of the repository `repo` into `tree`.
fn extract(repo: &Path, commit: &str, tree: &Path) -> Result<(), String> {
    let mut archive = Command::new("git")
        .current_dir(repo)
        .args(["archive", "--format=tar", commit])
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("running git archive: {e}"))?;
    let stdout = archive.stdout.take().expect("piped");
    let tar = Command::new("tar")
        .arg("-x")
        .arg("-C")
        .arg(tree)
        .stdin(stdout)
        .status()
        .map_err(|e| format!("running tar: {e}"))?;
    let archived = archive
        .wait()
        .map_err(|e| format!("running git archive: {e}"))?;
    if !(archived.success() && tar.success()) {
        return Err(format!(
            "extracting {commit}: git archive {archived}, tar {tar}"
        ));
    }
    Ok(())
}

fn git_output(repo: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .map_err(|e| format!("running git: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(ids: &[&str]) -> Vec<(String, String)> {
        ids.iter()
            .map(|id| (format!("v{id}"), (*id).to_owned()))
            .collect()
    }

    fn tag(id: &str) -> Older {
        Older::Tag {
            revision: format!("v{id}"),
            release_id: id.to_owned(),
        }
    }

    #[test]
    fn release_tags_are_versions_with_a_v() {
        assert_eq!(release_id_of_tag("v0.1.0"), Some("0.1.0".to_owned()));
        assert_eq!(
            release_id_of_tag("v1.2.3-rc.1"),
            Some("1.2.3-rc.1".to_owned())
        );
        assert_eq!(
            release_id_of_tag("v1.2.3+build.5"),
            Some("1.2.3+build.5".to_owned())
        );
        assert_eq!(release_id_of_tag("0.1.0"), None);
        assert_eq!(release_id_of_tag("v1.2"), None);
        assert_eq!(release_id_of_tag("vnext"), None);
        assert_eq!(release_id_of_tag("v1.2.3/x"), None);
        assert_eq!(release_id_of_tag("v1.x.3"), None);
    }

    #[test]
    fn the_floor_is_read_from_the_client() {
        let source = "/// doc\npub const OLDEST_SUPPORTED_SERVER: &str = \"0.1.0-0\";\n";
        assert_eq!(floor(source), Some("0.1.0-0".to_owned()));
        assert_eq!(floor("const X: &str = \"1\";"), None);
        let real = std::fs::read_to_string(workspace_root().join(FLOOR_SOURCE)).unwrap();
        assert!(floor(&real).is_some(), "{FLOOR_SOURCE} has no floor");
    }

    #[test]
    fn without_release_tags_the_tree_runs_against_itself() {
        let matrix = plan(&[], "0.1.0-dev", "0.1.0-0");
        assert_eq!(matrix.older, [Older::Tree]);
        assert!(matrix.skipped.is_empty());
    }

    #[test]
    fn one_release_tag_runs_beside_the_tree() {
        let matrix = plan(&tags(&["0.1.0"]), "0.2.0-dev", "0.1.0-0");
        assert_eq!(matrix.older, [Older::Tree, tag("0.1.0")]);
    }

    #[test]
    fn the_oldest_and_newest_supported_tags_are_tested() {
        let matrix = plan(
            &tags(&["0.3.0", "0.1.0", "0.10.0", "0.2.0"]),
            "0.11.0-dev",
            "0.1.0-0",
        );
        assert_eq!(matrix.older, [Older::Tree, tag("0.1.0"), tag("0.10.0")]);
        assert!(matrix.skipped.is_empty());
    }

    #[test]
    fn tags_below_the_floor_or_not_older_than_the_client_are_left_out() {
        let matrix = plan(
            &tags(&["0.1.0", "0.2.0", "0.3.0", "0.4.0", "0.5.0"]),
            "0.4.0",
            "0.2.0",
        );
        assert_eq!(matrix.older, [Older::Tree, tag("0.2.0"), tag("0.3.0")]);
        assert_eq!(
            matrix.skipped,
            [
                (
                    "v0.1.0".to_owned(),
                    "below the Client's floor 0.2.0".to_owned()
                ),
                (
                    "v0.4.0".to_owned(),
                    "not older than the Client's 0.4.0".to_owned()
                ),
                (
                    "v0.5.0".to_owned(),
                    "not older than the Client's 0.4.0".to_owned()
                ),
            ]
        );
    }

    /// A fake tree's `cargo xtask build-server --release-id ID`: writes a
    /// `neno-server` whose `version` reports `REPORTED` with `ID` replaced,
    /// and prints its path, as the real one does.
    const FAKE_XTASK: &str = r##"use std::os::unix::fs::PermissionsExt;
const REPORTED: &str = "ID";
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    assert_eq!(args[..2], ["build-server", "--release-id"]);
    let id = &args[2];
    let dir = format!("target/release-ids/{id}");
    std::fs::create_dir_all(&dir).unwrap();
    let path = format!("{dir}/neno-server");
    let script = format!("#!/bin/sh\necho 'release-id: {}'\n", REPORTED.replace("ID", id));
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    println!("{path}");
}
"##;

    fn git(repo: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(repo)
            .args([
                "-c",
                "user.name=neno test",
                "-c",
                "user.email=test@neno.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "tag.gpgsign=false",
            ])
            .args(args)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// `ci compat`'s path for a release tag, end to end in a scratch
    /// repository whose tree is a stand-in for neno's (its own `cargo
    /// xtask build-server`): the tag is found, the matrix takes it, the
    /// tag's commit (not HEAD) is extracted and built by its own tree as
    /// that Release, the binary is checked and then reused, and a Release
    /// that reports another ID is refused.
    #[test]
    fn a_release_tag_is_found_and_built_from_its_own_tree() {
        let scratch = target_dir()
            .join("compat-test")
            .join(std::process::id().to_string());
        let _ = fs::remove_dir_all(&scratch);
        let repo = scratch.join("repo");
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::create_dir_all(repo.join(".cargo")).unwrap();
        fs::write(
            repo.join("Cargo.toml"),
            "[package]\nname = \"fake-xtask\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[workspace]\n",
        )
        .unwrap();
        fs::write(
            repo.join(".cargo/config.toml"),
            "[alias]\nxtask = \"run --quiet --\"\n",
        )
        .unwrap();
        fs::write(repo.join(".gitignore"), "/target\n").unwrap();
        // As in neno's own repository: whatever core.autocrlf says.
        fs::write(repo.join(".gitattributes"), "* text=auto eol=lf\n").unwrap();
        fs::write(repo.join("src/main.rs"), FAKE_XTASK).unwrap();
        git(&repo, &["init", "--quiet"]);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "--quiet", "-m", "release"]);
        git(&repo, &["tag", "v0.0.1"]);
        git(&repo, &["tag", "not-a-release"]);
        // HEAD moves on: building it would report another Release.
        fs::write(
            repo.join("src/main.rs"),
            FAKE_XTASK.replace("REPORTED: &str = \"ID\"", "REPORTED: &str = \"from-head\""),
        )
        .unwrap();
        git(&repo, &["commit", "--quiet", "-am", "after the release"]);

        let tags = release_tags(&repo).unwrap();
        assert_eq!(tags, [("v0.0.1".to_owned(), "0.0.1".to_owned())]);
        let matrix = plan(&tags, "0.1.0-dev", "0.0.1");
        assert_eq!(matrix.older, [Older::Tree, tag("0.0.1")]);

        let compat = scratch.join("compat");
        let (tree, bin) = build_tag(&repo, &compat, "v0.0.1", "0.0.1").unwrap();
        assert_eq!(tree, compat.join("0.0.1/src"));
        assert_eq!(
            bin,
            compat.join("0.0.1/neno-server").canonicalize().unwrap()
        );
        assert_eq!(release_id_of_binary(&bin).unwrap(), "0.0.1");
        assert_eq!(
            fs::read_to_string(tree.join("src/main.rs")).unwrap(),
            FAKE_XTASK,
            "the tag's commit, not HEAD, is extracted"
        );
        let built = fs::metadata(&bin).unwrap().modified().unwrap();

        let (_, again) = build_tag(&repo, &compat, "v0.0.1", "0.0.1").unwrap();
        assert_eq!(again, bin);
        assert_eq!(
            fs::metadata(&again).unwrap().modified().unwrap(),
            built,
            "an unchanged tag's Release is reused"
        );

        let refused = build_tag(&repo, &compat, "HEAD", "0.0.2").unwrap_err();
        assert!(
            refused.contains("built Release from-head, not 0.0.2"),
            "{refused}"
        );
        fs::remove_dir_all(&scratch).unwrap();
    }
}
