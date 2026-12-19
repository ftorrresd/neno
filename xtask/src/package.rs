//! Releases (spec: "Release artifacts"): `cargo xtask package` builds one,
//! `cargo xtask check-release` checks one, `cargo xtask smoke` runs one on
//! a stock AlmaLinux 9 display stack and traces what it loads.
//!
//! A release directory (`target/package/<release-id>/`) holds:
//! - `neno`, the Client, with `neno-server` embedded (compressed);
//! - `neno-server`, the standalone static server, byte for byte the one
//!   embedded;
//! - `neno.debug` and `neno-server.debug`, their separate debug symbols
//!   (both binaries are stripped and name them with `.gnu_debuglink`);
//! - `LICENSES`, which both binaries also print (`neno licenses`);
//! - `sbom.cdx.json`, a CycloneDX SBOM of everything in either binary;
//! - `manifest.json`: the release ID both binaries share, each artifact's
//!   SHA-256 and size, the embedded server's, the source revision and the
//!   toolchains;
//! - `SHA256SUMS` of every other file, as `sha256sum -c` reads it.
//!
//! Every file is built and checked, but a GitHub release carries only the
//! executables in [`PUBLISHED`], named `<program>-<os>-<arch>`:
//! `cargo xtask ci release` copies them into `<DIR>.published/`. With
//! `--tag v<version>` it builds that tag's Release ID, refusing a tag that
//! doesn't name the workspace's version. The rest of the release directory
//! stays a CI artifact.
//!
//! Both binaries are built in the builder image
//! (`tools/images/builder-almalinux-9`): AlmaLinux 9's glibc 2.34, GCC and
//! binutils, with the pinned Rust (`rust-toolchain.toml`) and Zig
//! (`.zig-version`) mounted read-only, with every crate fetched beforehand
//! (`--frozen`) and paths remapped, so the binaries don't depend on where
//! the tree is.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::licenses::{self, CLIENT_TARGET, Inventory};
use crate::{SERVER_TARGET, elf, option_value, run, toolchains, workspace_root};

/// The builder image's definition, relative to the workspace.
const BUILDER_IMAGE: &str = "tools/images/builder-almalinux-9";
/// The smoke runs' desktop image, relative to the workspace.
pub const DESKTOP_IMAGE: &str = "tools/images/desktop-almalinux-9";
/// The packages of the builder image that decide what the Client links
/// against; the manifest records their versions.
const BUILDER_PACKAGES: &[&str] = &["glibc", "glibc-devel", "gcc", "binutils"];

/// The artifacts besides the manifest and `SHA256SUMS`, in the order the
/// manifest lists them.
pub const ARTIFACTS: &[&str] = &[
    "neno",
    "neno-server",
    "neno.debug",
    "neno-server.debug",
    "LICENSES",
    "sbom.cdx.json",
];

/// What a GitHub release carries: each published artifact under its
/// published name, `<program>-<os>-<arch>` (`.exe` on Windows), with no
/// version, so that `releases/latest/download/<name>` never changes.
pub const PUBLISHED: &[(&str, &str)] = &[("neno", "neno-linux-x86_64")];

/// Copies the release `dir`'s published artifacts into `<dir>.published/`
/// (emptied first) under their published names, executable by all.
/// Returns that directory.
fn publish(dir: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;

    let out = PathBuf::from(format!("{}.published", dir.display()));
    if out.exists() {
        std::fs::remove_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    }
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    for (artifact, name) in PUBLISHED {
        let to = out.join(name);
        write(&to, &read(&dir.join(artifact))?)?;
        std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("{}: {e}", to.display()))?;
    }
    Ok(out)
}

/// `cargo xtask ci release [--release-id ID | --tag TAG]`: packages,
/// checks and smoke-runs a release, then copies what a GitHub release
/// carries into `<DIR>.published/` and prints that directory.
pub fn ci_release(args: &[&str]) -> Result<(), String> {
    let args = package_args(args, env!("CARGO_PKG_VERSION"))?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let dir = package(&args)?;
    crate::smoke::smoke(&dir)?;
    println!("{}", publish(&dir)?.display());
    Ok(())
}

/// `ci release`'s arguments as `package` takes them: a release tag
/// becomes its Release ID (see [`tagged_release_id`]), checked against
/// the workspace's `version`.
fn package_args(args: &[&str], version: &str) -> Result<Vec<String>, String> {
    let mut rewritten: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let Some(at) = args.iter().position(|arg| *arg == "--tag") else {
        return Ok(rewritten);
    };
    let tag = args
        .get(at + 1)
        .ok_or("--tag needs a release tag (v<version>)")?;
    if !option_value(args, "--release-id").is_empty() {
        return Err("give --tag or --release-id, not both".to_owned());
    }
    let id = tagged_release_id(tag, version)?;
    rewritten.splice(at..at + 2, ["--release-id".to_owned(), id]);
    Ok(rewritten)
}

/// The Release ID of the release tag `tag` (`v<version>`), which must name
/// the workspace's `version`, build metadata aside: a tag pushed before
/// Cargo.toml's version was bumped would publish binaries that report
/// another version than their tag's.
fn tagged_release_id(tag: &str, version: &str) -> Result<String, String> {
    let id = crate::compat::release_id_of_tag(tag).ok_or_else(|| {
        format!("{tag:?} is not a release tag (v<MAJOR>.<MINOR>.<PATCH>[-pre][+build])")
    })?;
    let tagged = id.split('+').next().unwrap_or(&id);
    if tagged != version {
        return Err(format!(
            "the tag {tag} names version {tagged}, but the workspace's version (Cargo.toml) is \
             {version}: bump it, or tag v{version}"
        ));
    }
    Ok(id)
}

/// `cargo xtask package [--release-id ID] [--out DIR]`: builds a release
/// and checks it (`check-release`). Prints the release directory.
pub fn package(args: &[&str]) -> Result<PathBuf, String> {
    let release_id = option_value(args, "--release-id").first().map_or_else(
        || format!("{}-dev", env!("CARGO_PKG_VERSION")),
        |id| (*id).to_owned(),
    );
    if !is_release_id(&release_id) {
        return Err(format!(
            "release ID {release_id:?} must be 1-64 characters from [A-Za-z0-9._+-], not starting with '.'"
        ));
    }
    let out = match option_value(args, "--out").first() {
        Some(dir) => PathBuf::from(dir),
        None => crate::target_dir().join("package").join(&release_id),
    };
    if out.exists() {
        std::fs::remove_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    }
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let out = out
        .canonicalize()
        .map_err(|e| format!("{}: {e}", out.display()))?;

    let rust = toolchains::rust_version()?;
    let zig = toolchains::zig()?;
    let zig_version = toolchains::pinned_zig()?;
    let builder = Image::build(BUILDER_IMAGE)?;
    // The builds are offline: every crate is fetched here first.
    run(crate::cargo().args(["fetch", "--locked"]))?;

    // The notices go into both binaries, so they come first.
    let inventory = licenses::inventory()?;
    licenses::check_licenses_dir(&inventory.components)?;
    write(
        &out.join("LICENSES"),
        licenses::notices(&inventory, &release_id)?.as_bytes(),
    )?;

    let build = Build {
        image: &builder,
        zig: &zig,
        target_dir: crate::target_dir().join("package/build"),
        release_id: &release_id,
        licenses: out.join("LICENSES"),
    };
    let server = build.cargo("neno-server", SERVER_TARGET, None)?;
    build.split_debug(&server, &out.join("neno-server"))?;
    let client = build.cargo("neno", CLIENT_TARGET, Some(&out.join("neno-server")))?;
    build.split_debug(&client, &out.join("neno"))?;
    licenses::check_native_libraries(&build.linked_native_libraries()?, &inventory.components)?;

    write(
        &out.join("sbom.cdx.json"),
        format!("{:#}\n", sbom(&inventory, &release_id)).as_bytes(),
    )?;
    let manifest = manifest(&out, &release_id, &rust, &zig_version, &builder)?;
    write(
        &out.join("manifest.json"),
        format!("{manifest:#}\n").as_bytes(),
    )?;
    let mut names: Vec<&str> = ARTIFACTS.to_vec();
    names.push("manifest.json");
    write(
        &out.join("SHA256SUMS"),
        sha256sums(&out, &names)?.as_bytes(),
    )?;

    check_release(&out)?;
    Ok(out)
}

/// `cargo test --no-run` of `package`'s `tests` in the builder image
/// (AlmaLinux 9's glibc, so they run in the AlmaLinux 9 test images
/// wherever CI builds them), into `target_dir`. Returns each test's
/// executable, by test name.
pub fn build_tests(
    package: &str,
    tests: &[&str],
    target_dir: &Path,
) -> Result<Vec<(String, PathBuf)>, String> {
    let zig = toolchains::zig()?;
    let builder = Image::build(BUILDER_IMAGE)?;
    run(crate::cargo().args(["fetch", "--locked"]))?;
    let build = Build {
        image: &builder,
        zig: &zig,
        target_dir: target_dir.to_owned(),
        release_id: &format!("{}-dev", env!("CARGO_PKG_VERSION")),
        // Tests need no release's LICENSES file (an empty NENO_LICENSES).
        licenses: PathBuf::new(),
    };
    let mut args = vec![
        "CARGO_PROFILE_DEV_DEBUG=line-tables-only",
        "cargo",
        "test",
        "--frozen",
        "--no-run",
        "--message-format=json-render-diagnostics",
        "--package",
        package,
    ];
    for test in tests {
        args.extend(["--test", test]);
    }
    let mut command = build.command(&args)?;
    let output = command
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| format!("running podman: {e}"))?;
    if !output.status.success() {
        return Err(format!("building the tests of {package} failed"));
    }
    let executables = test_executables(&String::from_utf8_lossy(&output.stdout));
    for test in tests {
        if !executables.iter().any(|(name, _)| name == test) {
            return Err(format!("cargo built no executable for the test {test}"));
        }
    }
    Ok(executables)
}

/// The test executables in Cargo's JSON messages, by test name.
pub fn test_executables(messages: &str) -> Vec<(String, PathBuf)> {
    messages
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["reason"] == "compiler-artifact")
        .filter(|message| {
            message["target"]["kind"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|kind| kind == "test"))
        })
        .filter_map(|message| {
            let name = message["target"]["name"].as_str()?.to_owned();
            let executable = PathBuf::from(message["executable"].as_str()?);
            Some((name, executable))
        })
        .collect()
}

/// `cargo xtask check-release DIR`: the packaging checks of a release
/// directory. Every artifact matches its hash in the manifest and in
/// `SHA256SUMS`; the Client's embedded `neno-server` is the standalone one
/// (its declared and inflated hash both equal the manifest's); both
/// binaries report the manifest's release ID and print `LICENSES`; both
/// pass the ELF audit with their debug files. The binaries run in the
/// builder image, an AlmaLinux 9.
pub fn check_release(dir: &Path) -> Result<(), String> {
    let dir = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let manifest: Value = serde_json::from_slice(&read(&dir.join("manifest.json"))?)
        .map_err(|e| format!("manifest.json: {e}"))?;
    let mut problems = Vec::new();

    let mut files = BTreeMap::new();
    for name in ARTIFACTS {
        let bytes = read(&dir.join(name))?;
        files.insert((*name).to_owned(), Artifact::of(&bytes));
    }
    problems.extend(manifest_problems(&manifest, &files));
    let sums = String::from_utf8_lossy(&read(&dir.join("SHA256SUMS"))?).into_owned();
    let mut listed = files.clone();
    listed.insert(
        "manifest.json".to_owned(),
        Artifact::of(&read(&dir.join("manifest.json"))?),
    );
    problems.extend(sha256sums_problems(&sums, &listed));

    let release_id = manifest["release_id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let builder = Image::build(BUILDER_IMAGE)?;
    let scratch = tempdir()?;
    let in_builder = |args: &[&str]| -> Result<Vec<u8>, String> {
        let mounts = [
            Mount::at(&dir, "/release", true),
            Mount::at(&scratch, "/scratch", false),
        ];
        output(&mut builder.command(&mounts, args))
    };
    let embedded: Value = serde_json::from_slice(&in_builder(&[
        "/release/neno",
        "embedded-server",
        "--extract",
        "/scratch/neno-server",
    ])?)
    .map_err(|e| format!("neno embedded-server: {e}"))?;
    problems.extend(embedded_problems(&manifest, &embedded));
    let extracted = Artifact::of(&read(&scratch.join("neno-server"))?);
    if Some(extracted.sha256.as_str()) != manifest["artifacts"]["neno-server"]["sha256"].as_str() {
        problems.push(format!(
            "the neno-server that neno embedded-server extracts has SHA-256 {}, not the manifest's",
            extracted.sha256
        ));
    }

    let version =
        String::from_utf8_lossy(&in_builder(&["/release/neno", "--version"])?).into_owned();
    if version.trim() != format!("neno {release_id}") {
        problems.push(format!(
            "neno --version prints {:?}, not neno {release_id}",
            version.trim()
        ));
    }
    let server_version =
        String::from_utf8_lossy(&in_builder(&["/release/neno-server", "version"])?).into_owned();
    if !server_version
        .lines()
        .any(|line| line == format!("release-id: {release_id}"))
    {
        problems.push(format!(
            "neno-server version doesn't print release-id: {release_id}:\n{server_version}"
        ));
    }
    let notices = read(&dir.join("LICENSES"))?;
    for binary in ["neno", "neno-server"] {
        if in_builder(&[&format!("/release/{binary}"), "licenses"])? != notices {
            problems.push(format!(
                "{binary} licenses doesn't print the release's LICENSES"
            ));
        }
    }

    let _ = std::fs::remove_dir_all(&scratch);

    for (binary, role) in [
        ("neno", elf::Role::Client),
        ("neno-server", elf::Role::Server),
    ] {
        let exe = read(&dir.join(binary))?;
        let debug = read(&dir.join(format!("{binary}.debug")))?;
        for problem in elf::audit(role, &exe, Some(&debug), elf::DISPATCHED)? {
            problems.push(format!("{binary}: {problem}"));
        }
    }

    if problems.is_empty() {
        eprintln!("xtask: {} passed the release checks", dir.display());
        Ok(())
    } else {
        Err(format!(
            "{} fails the release checks:\n  {}",
            dir.display(),
            problems.join("\n  ")
        ))
    }
}

/// An artifact's SHA-256 (lowercase hex) and size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    pub sha256: String,
    pub size: u64,
}

impl Artifact {
    pub fn of(bytes: &[u8]) -> Artifact {
        Artifact {
            sha256: hex(&Sha256::digest(bytes)),
            size: bytes.len() as u64,
        }
    }
}

/// What's wrong with `manifest` given the artifacts' actual hashes: an
/// artifact missing, a hash or size that differs, an embedded server that
/// isn't the standalone one or has another release ID.
pub fn manifest_problems(manifest: &Value, files: &BTreeMap<String, Artifact>) -> Vec<String> {
    let mut problems = Vec::new();
    let release_id = manifest["release_id"].as_str().unwrap_or_default();
    if !is_release_id(release_id) {
        problems.push(format!(
            "the manifest's release ID {release_id:?} isn't one"
        ));
    }
    let artifacts = manifest["artifacts"].as_object();
    for (name, actual) in files {
        let entry = &manifest["artifacts"][name];
        match (entry["sha256"].as_str(), entry["size"].as_u64()) {
            (Some(sha256), Some(size)) => {
                if sha256 != actual.sha256 {
                    problems.push(format!(
                        "{name} has SHA-256 {}, the manifest says {sha256}",
                        actual.sha256
                    ));
                }
                if size != actual.size {
                    problems.push(format!(
                        "{name} is {} bytes, the manifest says {size}",
                        actual.size
                    ));
                }
            }
            _ => problems.push(format!("the manifest has no hash and size for {name}")),
        }
    }
    for name in artifacts.into_iter().flat_map(|a| a.keys()) {
        if !files.contains_key(name) {
            problems.push(format!(
                "the manifest lists {name}, which the release doesn't have"
            ));
        }
    }
    let embedded = &manifest["embedded_server"];
    if embedded["sha256"] != manifest["artifacts"]["neno-server"]["sha256"] {
        problems.push(format!(
            "the manifest's embedded neno-server ({}) isn't the standalone neno-server ({})",
            embedded["sha256"], manifest["artifacts"]["neno-server"]["sha256"]
        ));
    }
    if embedded["release_id"].as_str() != Some(release_id) {
        problems.push(format!(
            "the manifest's embedded neno-server has release ID {}, not {release_id}",
            embedded["release_id"]
        ));
    }
    problems
}

/// What's wrong with the Client's own description of its embedded server
/// (`neno embedded-server`) against the manifest: its declared hash (the
/// one the Client makes Hosts prove), the hash of what it inflates, its
/// size or its release ID.
pub fn embedded_problems(manifest: &Value, embedded: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    let expected = &manifest["artifacts"]["neno-server"];
    for (field, what) in [("sha256", "declares"), ("inflated_sha256", "inflates to")] {
        if embedded[field] != expected["sha256"] {
            problems.push(format!(
                "neno's embedded neno-server {what} SHA-256 {}, the manifest's neno-server is {}",
                embedded[field], expected["sha256"]
            ));
        }
    }
    for field in ["size", "inflated_size"] {
        if embedded[field] != expected["size"] {
            problems.push(format!(
                "neno's embedded neno-server has {field} {}, the manifest's neno-server is {} bytes",
                embedded[field], expected["size"]
            ));
        }
    }
    if embedded["release_id"] != manifest["release_id"] {
        problems.push(format!(
            "neno's embedded neno-server has release ID {}, the manifest's is {}",
            embedded["release_id"], manifest["release_id"]
        ));
    }
    problems
}

/// `SHA256SUMS` for `names` in `dir`, in `sha256sum`'s format.
fn sha256sums(dir: &Path, names: &[&str]) -> Result<String, String> {
    let mut text = String::new();
    for name in names {
        let _ = writeln!(
            text,
            "{}  {name}",
            Artifact::of(&read(&dir.join(name))?).sha256
        );
    }
    Ok(text)
}

/// What's wrong with a `SHA256SUMS` file given the files' actual hashes.
pub fn sha256sums_problems(sums: &str, files: &BTreeMap<String, Artifact>) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen = BTreeMap::new();
    for line in sums.lines() {
        match line.split_once("  ") {
            Some((sha256, name)) => {
                seen.insert(name.to_owned(), sha256.to_owned());
            }
            None => problems.push(format!("SHA256SUMS has a line it can't read: {line:?}")),
        }
    }
    for (name, actual) in files {
        match seen.get(name) {
            Some(sha256) if *sha256 == actual.sha256 => {}
            Some(sha256) => problems.push(format!(
                "SHA256SUMS says {name} is {sha256}, it is {}",
                actual.sha256
            )),
            None => problems.push(format!("SHA256SUMS doesn't list {name}")),
        }
    }
    for name in seen.keys() {
        if !files.contains_key(name) {
            problems.push(format!(
                "SHA256SUMS lists {name}, which the release doesn't have"
            ));
        }
    }
    problems
}

/// The release manifest of the artifacts in `out`.
fn manifest(
    out: &Path,
    release_id: &str,
    rust: &str,
    zig: &str,
    builder: &Image,
) -> Result<Value, String> {
    let mut artifacts = serde_json::Map::new();
    for name in ARTIFACTS {
        let artifact = Artifact::of(&read(&out.join(name))?);
        artifacts.insert(
            (*name).to_owned(),
            json!({ "sha256": artifact.sha256, "size": artifact.size }),
        );
    }
    let server = &artifacts["neno-server"];
    let embedded = json!({
        "release_id": release_id,
        "sha256": server["sha256"],
        "size": server["size"],
        "compression": "zlib",
    });
    let commit = git(&["rev-parse", "HEAD"])?;
    let dirty = !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty();
    let mut packages = serde_json::Map::new();
    for package in BUILDER_PACKAGES {
        let mut command = builder.command(
            &[],
            &["rpm", "-q", "--qf", "%{VERSION}-%{RELEASE}", package],
        );
        packages.insert(
            (*package).to_owned(),
            Value::String(String::from_utf8_lossy(&output(&mut command)?).into_owned()),
        );
    }
    Ok(json!({
        "release_id": release_id,
        "version": env!("CARGO_PKG_VERSION"),
        "source": { "commit": commit, "dirty": dirty },
        "artifacts": artifacts,
        "embedded_server": embedded,
        "targets": {
            "neno": format!("{CLIENT_TARGET}, glibc {}.{}", elf::GLIBC_BASELINE.0, elf::GLIBC_BASELINE.1),
            "neno-server": format!("{SERVER_TARGET}, fully static"),
        },
        "toolchains": {
            "rust": rust,
            "zig": zig,
            "builder": {
                "definition": format!("{BUILDER_IMAGE}/Containerfile"),
                "definition_sha256": builder.definition_sha256,
                "base_image": builder.base_image,
                "packages": packages,
            },
        },
    }))
}

/// A CycloneDX 1.5 SBOM of the release: every crate in either binary, the
/// Rust standard library, and the native code, fonts and Themes of
/// `licenses/`.
pub fn sbom(inventory: &Inventory, release_id: &str) -> Value {
    let mut components = Vec::new();
    for krate in &inventory.crates {
        let mut component = json!({
            "type": "library",
            "bom-ref": format!("pkg:cargo/{}@{}", krate.name, krate.version),
            "name": krate.name,
            "version": krate.version,
            "purl": format!("pkg:cargo/{}@{}", krate.name, krate.version),
            "licenses": [{ "expression": krate.licence }],
            "properties": [{ "name": "neno:binaries", "value": binaries(krate.binaries) }],
        });
        if let Some(checksum) = &krate.checksum {
            component["hashes"] = json!([{ "alg": "SHA-256", "content": checksum }]);
        }
        if let Some(repository) = &krate.repository {
            component["externalReferences"] = json!([{ "type": "vcs", "url": repository }]);
        }
        components.push(component);
    }
    components.push(json!({
        "type": "library",
        "bom-ref": "rust-std",
        "name": "Rust standard library",
        "version": inventory.rust_version,
        "licenses": [{ "expression": "MIT OR Apache-2.0" }],
        "properties": [{ "name": "neno:binaries", "value": "neno and neno-server" }],
    }));
    for native in &inventory.components {
        components.push(json!({
            "type": "library",
            "bom-ref": format!("licenses/{}", native.dir),
            "name": native.project,
            "version": native.version,
            "licenses": [{ "expression": spdx_expression(&native.licence) }],
            "properties": [{ "name": "neno:how", "value": native.how }],
        }));
    }
    json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "bom-ref": "neno",
                "name": "neno",
                "version": release_id,
                "licenses": [{ "expression": "MIT OR Apache-2.0" }],
            },
        },
        "components": components,
    })
}

fn binaries(binaries: licenses::Binaries) -> &'static str {
    match (binaries.client, binaries.server) {
        (true, true) => "neno and neno-server",
        (true, false) => "neno",
        (false, true) => "neno-server",
        (false, false) => "",
    }
}

/// The SPDX expression at the start of a `licenses/README.md` licence
/// cell (which may add a remark in parentheses).
fn spdx_expression(cell: &str) -> String {
    cell.split(" (").next().unwrap_or(cell).trim().to_owned()
}

/// A container image built from a definition directory in the workspace,
/// tagged with its Containerfile's hash, so a changed definition builds a
/// new image and an unchanged one is reused.
pub struct Image {
    pub tag: String,
    pub definition_sha256: String,
    /// The `FROM` line's image, pinned by digest.
    pub base_image: String,
}

impl Image {
    pub fn build(definition: &str) -> Result<Image, String> {
        let dir = workspace_root().join(definition);
        let containerfile = read(&dir.join("Containerfile"))?;
        let definition_sha256 = hex(&Sha256::digest(&containerfile));
        let name = Path::new(definition).file_name().unwrap().to_string_lossy();
        let tag = format!("localhost/neno-{name}:{}", &definition_sha256[..16]);
        let base_image = String::from_utf8_lossy(&containerfile)
            .lines()
            .find_map(|line| line.strip_prefix("FROM "))
            .map(|image| image.trim().to_owned())
            .ok_or_else(|| format!("{definition}/Containerfile has no FROM"))?;
        let exists = Command::new("podman")
            .args(["image", "exists", &tag])
            .status()
            .map_err(|e| format!("running podman: {e}"))?;
        if !exists.success() {
            run(Command::new("podman")
                .args(["build", "--tag", &tag])
                .arg(&dir))?;
        }
        Ok(Image {
            tag,
            definition_sha256,
            base_image,
        })
    }

    /// `podman run` of `args` in this image as the calling user, without a
    /// network, with `mounts` bound at the same paths or as given.
    pub fn command(&self, mounts: &[Mount], args: &[&str]) -> Command {
        self.command_on(Network::None, mounts, args)
    }

    /// [`Image::command`] on the given network.
    pub fn command_on(&self, network: Network, mounts: &[Mount], args: &[&str]) -> Command {
        let mut command = Command::new("podman");
        command.args([
            "run",
            "--rm",
            "--userns=keep-id",
            "--security-opt=label=disable",
        ]);
        match network {
            Network::None => {
                command.arg("--network=none");
            }
            Network::Own => {}
            Network::Host => {
                command.arg("--network=host");
            }
        }
        for mount in mounts {
            // --mount, not -v: -v misreads some paths (`.../0.17.1:ro`).
            command.arg("--mount").arg(format!(
                "type=bind,src={},dst={}{}",
                mount.src.display(),
                mount.dst.display(),
                if mount.read_only { ",ro" } else { "" }
            ));
        }
        command.arg(&self.tag).args(args);
        command
    }
}

/// The network a container gets.
pub enum Network {
    /// None at all.
    None,
    /// Its own, which reaches the internet.
    Own,
    /// The machine's: it reaches ports published on `127.0.0.1`.
    Host,
}

/// A directory bound into a container.
pub struct Mount {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub read_only: bool,
}

impl Mount {
    /// `path` at the same path, writable.
    pub fn rw(path: &Path) -> Mount {
        Mount {
            src: path.to_owned(),
            dst: path.to_owned(),
            read_only: false,
        }
    }

    /// `path` at the same path, read-only.
    pub fn ro(path: &Path) -> Mount {
        Mount {
            src: path.to_owned(),
            dst: path.to_owned(),
            read_only: true,
        }
    }

    /// `src` at `dst`.
    pub fn at(src: &Path, dst: &str, read_only: bool) -> Mount {
        Mount {
            src: src.to_owned(),
            dst: PathBuf::from(dst),
            read_only,
        }
    }
}

/// Builds the release binaries in the builder image.
struct Build<'a> {
    image: &'a Image,
    zig: &'a Path,
    target_dir: PathBuf,
    release_id: &'a str,
    /// The release's LICENSES file, or empty for none.
    licenses: PathBuf,
}

impl Build<'_> {
    fn home() -> Result<PathBuf, String> {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| "HOME isn't set".to_owned())
    }

    fn cargo_home() -> Result<PathBuf, String> {
        Ok(std::env::var_os("CARGO_HOME")
            .map(PathBuf::from)
            .unwrap_or(Build::home()?.join(".cargo")))
    }

    fn rustup_home() -> Result<PathBuf, String> {
        Ok(std::env::var_os("RUSTUP_HOME")
            .map(PathBuf::from)
            .unwrap_or(Build::home()?.join(".rustup")))
    }

    /// The mounts and environment of a build: the workspace (where the
    /// target directory is) and Cargo's home (its registry; the build is
    /// offline) writable, the toolchains read-only, libghostty-vt's build
    /// cache (`~/.cache/neno`) writable.
    fn command(&self, args: &[&str]) -> Result<Command, String> {
        let root = workspace_root();
        let home = Build::home()?;
        let cargo_home = Build::cargo_home()?;
        let rustup_home = Build::rustup_home()?;
        let zig = on_path(self.zig)
            .canonicalize()
            .map_err(|e| format!("{}: {e}", self.zig.display()))?;
        let neno_cache = home.join(".cache/neno");
        std::fs::create_dir_all(&neno_cache)
            .map_err(|e| format!("{}: {e}", neno_cache.display()))?;
        let zig_cache = self.target_dir.join("zig-cache");
        std::fs::create_dir_all(&zig_cache).map_err(|e| format!("{}: {e}", zig_cache.display()))?;
        let mounts = [
            Mount::rw(&root),
            Mount::rw(&cargo_home),
            Mount::ro(&rustup_home),
            Mount::ro(zig.parent().unwrap()),
            Mount::rw(&neno_cache),
        ];
        let root_str = root.to_str().ok_or("the workspace path isn't UTF-8")?;
        let mut shell = vec!["env", "--chdir", root_str];
        let assignments = [
            format!("HOME={}", home.display()),
            format!("CARGO_HOME={}", cargo_home.display()),
            format!("RUSTUP_HOME={}", rustup_home.display()),
            format!("PATH={}:/usr/bin:/bin", cargo_home.join("bin").display()),
            format!("NENO_ZIG={}", zig.display()),
            format!("ZIG_GLOBAL_CACHE_DIR={}", zig_cache.display()),
            format!("CARGO_TARGET_DIR={}", self.target_dir.display()),
            format!(
                "CARGO_BUILD_JOBS={}",
                std::env::var("CARGO_BUILD_JOBS").unwrap_or_else(|_| "6".to_owned())
            ),
            format!("NENO_RELEASE_ID={}", self.release_id),
            format!("NENO_LICENSES={}", self.licenses.display()),
            // Where the tree and the registry are doesn't reach the binaries.
            format!(
                "RUSTFLAGS=--remap-path-prefix={}=/neno --remap-path-prefix={}=/cargo",
                root.display(),
                cargo_home.display()
            ),
            "SOURCE_DATE_EPOCH=0".to_owned(),
        ];
        shell.extend(assignments.iter().map(String::as_str));
        shell.extend(args);
        // The network only reaches build scripts: Cargo is `--frozen`, and
        // neno-vt's build script fetches libghostty-vt (SHA-256 checked)
        // when ~/.cache/neno doesn't have it yet.
        Ok(self.image.command_on(Network::Own, &mounts, &shell))
    }

    /// `cargo build --release` of `package` for `target`, embedding
    /// `server` if given. Returns the binary.
    fn cargo(&self, package: &str, target: &str, server: Option<&Path>) -> Result<PathBuf, String> {
        let embed = server.map(|path| format!("NENO_EMBED_SERVER={}", path.display()));
        let mut args: Vec<&str> = embed.as_deref().into_iter().collect();
        args.extend([
            "cargo",
            "build",
            "--release",
            "--frozen",
            "--package",
            package,
            "--target",
            target,
        ]);
        run(&mut self.command(&args)?)?;
        let binary = self.target_dir.join(target).join("release").join(package);
        Ok(binary)
    }

    /// Writes `binary` stripped to `stripped` and its debug symbols to
    /// `stripped.debug`, which `stripped` names (`.gnu_debuglink`).
    fn split_debug(&self, binary: &Path, stripped: &Path) -> Result<(), String> {
        let dir = stripped.parent().unwrap();
        let name = stripped.file_name().unwrap().to_string_lossy().into_owned();
        let debug = format!("{name}.debug");
        std::fs::copy(binary, stripped).map_err(|e| format!("{}: {e}", binary.display()))?;
        let script = format!(
            "set -e; cd '{dir}'; objcopy --only-keep-debug --compress-debug-sections=zlib {name} {debug}; \
             objcopy --strip-all --add-gnu-debuglink={debug} {name}",
            dir = dir.display()
        );
        run(&mut self
            .image
            .command(&[Mount::rw(dir)], &["sh", "-c", &script]))
    }

    /// The native libraries the build scripts of the release builds link
    /// (`cargo:rustc-link-lib`), as `static=NAME` or `NAME`.
    fn linked_native_libraries(&self) -> Result<std::collections::BTreeSet<String>, String> {
        let mut linked = std::collections::BTreeSet::new();
        for target in [CLIENT_TARGET, SERVER_TARGET] {
            let build = self.target_dir.join(target).join("release/build");
            let Ok(entries) = std::fs::read_dir(&build) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(text) = std::fs::read_to_string(entry.path().join("output")) else {
                    continue;
                };
                linked.extend(text.lines().filter_map(link_lib));
            }
        }
        Ok(linked)
    }
}

/// The library of a `cargo:rustc-link-lib=[KIND[:MODIFIERS]=]NAME` line,
/// as `KIND=NAME` (modifiers dropped) or `NAME`.
pub fn link_lib(line: &str) -> Option<String> {
    let value = line
        .strip_prefix("cargo::rustc-link-lib=")
        .or_else(|| line.strip_prefix("cargo:rustc-link-lib="))?;
    Some(match value.split_once('=') {
        Some((kind, name)) => format!("{}={name}", kind.split(':').next().unwrap_or(kind)),
        None => value.to_owned(),
    })
}

/// Whether `id` can be a Release ID (the rule of `neno-server`'s build).
pub fn is_release_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

/// `program` as a path: itself if it has a directory, else where `PATH`
/// finds it.
fn on_path(program: &Path) -> PathBuf {
    if program.components().count() > 1 {
        return program.to_owned();
    }
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .map(|dir| dir.join(program))
        .find(|path| path.is_file())
        .unwrap_or_else(|| program.to_owned())
}

fn git(args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    command.args(args).current_dir(workspace_root());
    Ok(String::from_utf8_lossy(&output(&mut command)?)
        .trim()
        .to_owned())
}

/// Runs `command` and returns its standard output; fails with its
/// standard error.
fn output(command: &mut Command) -> Result<Vec<u8>, String> {
    let output = command
        .output()
        .map_err(|e| format!("running {command:?}: {e}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(format!(
            "{command:?} failed ({}):\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ))
    }
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A new empty directory under the target directory.
fn tempdir() -> Result<PathBuf, String> {
    let base = crate::target_dir().join("package/tmp");
    std::fs::create_dir_all(&base).map_err(|e| format!("{}: {e}", base.display()))?;
    for n in 0.. {
        let dir = base.join(format!("{}-{n}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> BTreeMap<String, Artifact> {
        ARTIFACTS
            .iter()
            .map(|name| ((*name).to_owned(), Artifact::of(name.as_bytes())))
            .collect()
    }

    fn manifest_of(files: &BTreeMap<String, Artifact>) -> Value {
        let artifacts: serde_json::Map<String, Value> = files
            .iter()
            .map(|(name, a)| (name.clone(), json!({ "sha256": a.sha256, "size": a.size })))
            .collect();
        let server = &files["neno-server"];
        json!({
            "release_id": "1.2.3",
            "artifacts": artifacts,
            "embedded_server": { "release_id": "1.2.3", "sha256": server.sha256, "size": server.size },
        })
    }

    fn embedded_of(files: &BTreeMap<String, Artifact>) -> Value {
        let server = &files["neno-server"];
        json!({
            "release_id": "1.2.3",
            "sha256": server.sha256,
            "size": server.size,
            "inflated_sha256": server.sha256,
            "inflated_size": server.size,
        })
    }

    #[test]
    fn a_consistent_release_has_no_problems() {
        let files = files();
        let manifest = manifest_of(&files);
        assert_eq!(manifest_problems(&manifest, &files), Vec::<String>::new());
        assert_eq!(
            embedded_problems(&manifest, &embedded_of(&files)),
            Vec::<String>::new()
        );
    }

    #[test]
    fn an_embedded_server_that_isnt_the_standalone_one_fails() {
        let files = files();
        let manifest = manifest_of(&files);
        let mut embedded = embedded_of(&files);
        embedded["sha256"] = json!(files["neno"].sha256);
        embedded["inflated_sha256"] = json!(files["neno"].sha256);
        let problems = embedded_problems(&manifest, &embedded);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("declares SHA-256"), "{problems:?}");

        let mut manifest = manifest_of(&files);
        manifest["embedded_server"]["sha256"] = json!(files["neno"].sha256);
        let problems = manifest_problems(&manifest, &files);
        assert!(
            problems
                .iter()
                .any(|p| p.contains("isn't the standalone neno-server")),
            "{problems:?}"
        );
    }

    #[test]
    fn another_release_id_fails() {
        let files = files();
        let manifest = manifest_of(&files);
        let mut embedded = embedded_of(&files);
        embedded["release_id"] = json!("1.2.2");
        assert_eq!(embedded_problems(&manifest, &embedded).len(), 1);
    }

    #[test]
    fn a_changed_or_missing_artifact_fails() {
        let mut files = files();
        let manifest = manifest_of(&files);
        files.insert("neno".to_owned(), Artifact::of(b"tampered"));
        files.remove("LICENSES");
        let problems = manifest_problems(&manifest, &files);
        assert!(
            problems.iter().any(|p| p.starts_with("neno has SHA-256")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.starts_with("neno is 8 bytes")),
            "{problems:?}"
        );
        assert!(
            problems
                .iter()
                .any(|p| p.contains("lists LICENSES, which the release doesn't have")),
            "{problems:?}"
        );
    }

    #[test]
    fn sha256sums_are_checked_both_ways() {
        let files = files();
        let mut sums: String = files
            .iter()
            .map(|(name, a)| format!("{}  {name}\n", a.sha256))
            .collect();
        assert_eq!(sha256sums_problems(&sums, &files), Vec::<String>::new());
        sums.push_str(&format!("{}  extra\n", "0".repeat(64)));
        let mut fewer = files.clone();
        fewer.insert("neno".to_owned(), Artifact::of(b"other"));
        let problems = sha256sums_problems(&sums, &fewer);
        assert_eq!(problems.len(), 2, "{problems:?}");
    }

    #[test]
    fn link_lib_lines_name_the_library() {
        assert_eq!(
            link_lib("cargo:rustc-link-lib=static=ghostty-vt").as_deref(),
            Some("static=ghostty-vt")
        );
        assert_eq!(
            link_lib("cargo::rustc-link-lib=static:+whole-archive=foo").as_deref(),
            Some("static=foo")
        );
        assert_eq!(link_lib("cargo:rustc-link-lib=dl").as_deref(), Some("dl"));
        assert_eq!(link_lib("cargo:rustc-link-search=native=/x"), None);
    }

    #[test]
    fn release_ids() {
        assert!(is_release_id("0.1.0"));
        assert!(is_release_id("0.1.0-dev+abc"));
        assert!(!is_release_id(".hidden"));
        assert!(!is_release_id("a/b"));
        assert!(!is_release_id(""));
    }

    #[test]
    fn readme_licence_cells_become_spdx_expressions() {
        assert_eq!(
            spdx_expression("MIT AND Unicode-3.0 (plus Bjoern Hoehrmann's MIT UTF-8 decoder)"),
            "MIT AND Unicode-3.0"
        );
        assert_eq!(spdx_expression("Apache-2.0 OR MIT"), "Apache-2.0 OR MIT");
    }

    /// A version like `1.100.1`: digits and dots, three parts.
    fn is_exact_version(version: &str) -> bool {
        let parts: Vec<&str> = version.split('.').collect();
        parts.len() == 3
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
    }

    /// The images the release is built and checked in start from a base
    /// image pinned by digest, never by a tag that moves.
    #[test]
    fn the_release_images_bases_are_pinned_by_digest() {
        for definition in [
            BUILDER_IMAGE,
            "tools/images/desktop-almalinux-9",
            "tools/images/display-almalinux-9",
        ] {
            let path = workspace_root().join(definition).join("Containerfile");
            let text = std::fs::read_to_string(&path).unwrap();
            let froms: Vec<&str> = text
                .lines()
                .filter_map(|line| line.strip_prefix("FROM "))
                .collect();
            assert!(!froms.is_empty(), "{definition} has a FROM line");
            for from in froms {
                let digest = from
                    .trim()
                    .split_once("@sha256:")
                    .map(|(_, digest)| digest)
                    .unwrap_or_else(|| panic!("{definition}: FROM {from} isn't pinned by digest"));
                assert!(
                    digest.len() == 64
                        && digest
                            .chars()
                            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
                    "{definition}: {from}"
                );
            }
        }
    }

    /// The toolchains mounted into the builder are the pinned ones: Rust
    /// and Zig are pinned to exact versions, and the builder image itself
    /// installs neither (they're mounted, so the image never decides them).
    #[test]
    fn the_toolchains_are_pinned_to_exact_versions() {
        let rust = crate::toolchains::pinned_rust().unwrap();
        assert!(
            is_exact_version(&rust),
            "rust-toolchain.toml channel {rust:?}"
        );
        let zig = crate::toolchains::pinned_zig().unwrap();
        assert!(is_exact_version(&zig), ".zig-version {zig:?}");

        let containerfile =
            std::fs::read_to_string(workspace_root().join(BUILDER_IMAGE).join("Containerfile"))
                .unwrap();
        let installs: Vec<&str> = containerfile
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .collect();
        for toolchain in ["rustup", "cargo", "rustc", "zig", "sh.rustup.rs", "ziglang"] {
            assert!(
                !installs.iter().any(|line| line.contains(toolchain)),
                "the builder image installs {toolchain}: {installs:?}"
            );
        }
    }

    /// A build in the builder runs Cargo from the workspace (so rustup's
    /// proxy applies rust-toolchain.toml), with no toolchain override in
    /// its environment, the Rust toolchains and Zig mounted read-only, and
    /// `NENO_ZIG` set to the Zig `toolchains::zig` checked.
    #[test]
    fn a_build_uses_the_mounted_pinned_toolchains() {
        let image = Image {
            tag: "localhost/neno-builder-almalinux-9:test".to_owned(),
            definition_sha256: String::new(),
            base_image: String::new(),
        };
        let target_dir = tempdir().unwrap();
        let zig = Path::new("/bin/sh").canonicalize().unwrap();
        let build = Build {
            image: &image,
            zig: &zig,
            target_dir: target_dir.clone(),
            release_id: "0.0.0-test",
            licenses: workspace_root().join("licenses"),
        };
        let command = build.command(&["cargo", "build"]).unwrap();
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let _ = std::fs::remove_dir_all(&target_dir);

        let after_image = args
            .iter()
            .position(|arg| arg == &image.tag)
            .expect("the image tag");
        let shell = &args[after_image + 1..];
        assert_eq!(
            &shell[..3],
            ["env", "--chdir", workspace_root().to_str().unwrap()],
            "Cargo runs in the workspace"
        );
        assert!(
            !shell.iter().any(|arg| arg.starts_with("RUSTUP_TOOLCHAIN=")
                || arg.starts_with("RUSTC=")
                || arg.contains("+stable")
                || arg.contains("+nightly")),
            "no toolchain override: {shell:?}"
        );
        assert!(
            shell.contains(&format!("NENO_ZIG={}", zig.display())),
            "{shell:?}"
        );
        let mounts: Vec<&String> = args[..after_image]
            .iter()
            .filter(|arg| arg.starts_with("type=bind"))
            .collect();
        let rustup_home = Build::rustup_home().unwrap();
        for read_only in [rustup_home.as_path(), zig.parent().unwrap()] {
            assert!(
                mounts.iter().any(|mount| mount.contains(&format!(
                    "src={},dst={},ro",
                    read_only.display(),
                    read_only.display()
                ))),
                "{} mounted read-only: {mounts:?}",
                read_only.display()
            );
        }
    }

    #[test]
    fn a_release_tag_gives_its_release_id_when_it_names_the_workspace_version() {
        assert_eq!(tagged_release_id("v0.0.2", "0.0.2").as_deref(), Ok("0.0.2"));
        assert_eq!(
            tagged_release_id("v0.0.2-rc.1", "0.0.2-rc.1").as_deref(),
            Ok("0.0.2-rc.1")
        );
        assert_eq!(
            tagged_release_id("v0.0.2+build.7", "0.0.2").as_deref(),
            Ok("0.0.2+build.7")
        );
    }

    #[test]
    fn a_tag_naming_another_version_is_refused_naming_both() {
        let error = tagged_release_id("v0.0.3", "0.0.2").unwrap_err();
        assert!(
            error.contains("0.0.3") && error.contains("0.0.2"),
            "{error}"
        );
        assert!(tagged_release_id("v0.0.2-rc.1", "0.0.2").is_err());
    }

    #[test]
    fn a_tag_that_isnt_a_release_tag_is_refused() {
        for tag in ["0.0.2", "vnext", "v0.2", "v0.0.2/x", "v"] {
            assert!(tagged_release_id(tag, "0.0.2").is_err(), "{tag}");
        }
    }

    #[test]
    fn ci_release_builds_a_tag_under_its_release_id() {
        assert_eq!(
            package_args(&["--tag", "v1.2.3"], "1.2.3"),
            Ok(vec!["--release-id".to_owned(), "1.2.3".to_owned()])
        );
        assert_eq!(
            package_args(&["--release-id", "x"], "1.2.3"),
            Ok(vec!["--release-id".to_owned(), "x".to_owned()])
        );
        assert_eq!(package_args(&[], "1.2.3"), Ok(vec![]));
    }

    #[test]
    fn ci_release_takes_a_tag_or_a_release_id_not_both() {
        let error =
            package_args(&["--tag", "v1.2.3", "--release-id", "1.2.3"], "1.2.3").unwrap_err();
        assert!(
            error.contains("--tag") && error.contains("--release-id"),
            "{error}"
        );
        assert!(package_args(&["--tag", "v1.2.4"], "1.2.3").is_err());
    }

    #[test]
    fn ci_release_refuses_a_tag_without_a_value() {
        for args in [&["--tag"][..], &["--tag", ""], &["--tag", "--out", "x"]] {
            assert!(package_args(args, "1.2.3").is_err(), "{args:?}");
        }
    }

    #[test]
    fn the_install_script_and_readme_name_the_published_client() {
        let command =
            "curl -fsSL https://raw.githubusercontent.com/ftorrresd/neno/master/install.sh | sh";
        let (_, client) = PUBLISHED
            .iter()
            .find(|(artifact, _)| *artifact == "neno")
            .expect("the Client is published");
        for file in ["install.sh", "README.md"] {
            let text = std::fs::read_to_string(workspace_root().join(file)).unwrap();
            assert!(text.contains(command), "{file} shows the install command");
            assert!(text.contains(client), "{file} names {client}");
        }
        let script = std::fs::read_to_string(workspace_root().join("install.sh")).unwrap();
        assert!(
            script.contains(&format!("ASSET={client}\n")),
            "install.sh downloads {client}"
        );
    }

    /// The names of the files in `dir`.
    fn names(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    /// A release directory with every artifact, each holding its own name.
    fn release_dir(root: &Path) -> PathBuf {
        let dir = root.join("1.2.3");
        std::fs::create_dir(&dir).unwrap();
        for name in ARTIFACTS.iter().chain(&["manifest.json", "SHA256SUMS"]) {
            std::fs::write(dir.join(name), format!("{name} bytes")).unwrap();
        }
        dir
    }

    #[test]
    fn a_release_publishes_only_the_client_named_for_its_platform() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let published = publish(&release_dir(root.path())).unwrap();

        assert_eq!(published, root.path().join("1.2.3.published"));
        assert_eq!(names(&published), ["neno-linux-x86_64"]);
        let client = published.join("neno-linux-x86_64");
        assert_eq!(std::fs::read_to_string(&client).unwrap(), "neno bytes");
        let mode = std::fs::metadata(&client).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[test]
    fn publishing_again_replaces_an_earlier_runs_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = release_dir(root.path());
        let earlier = root.path().join("1.2.3.published");
        std::fs::create_dir(&earlier).unwrap();
        std::fs::write(earlier.join("neno-server-linux-x86_64"), "stale").unwrap();
        std::fs::write(earlier.join("neno-linux-x86_64"), "stale").unwrap();

        let published = publish(&dir).unwrap();

        assert_eq!(names(&published), ["neno-linux-x86_64"]);
        assert_eq!(
            std::fs::read_to_string(published.join("neno-linux-x86_64")).unwrap(),
            "neno bytes"
        );
    }
}
