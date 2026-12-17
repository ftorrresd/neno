//! Builds libghostty-vt from its pinned release with the pinned Zig, and links
//! it statically.
//!
//! The build is cached outside the worktree, in
//! `$NENO_CACHE_DIR` (default `$XDG_CACHE_HOME/neno`, else `~/.cache/neno`):
//!
//! - `downloads/` holds the release tarballs, checked against pinned SHA-256s.
//! - `libghostty-vt/<key>/` holds one installed build (`lib/`, `include/`,
//!   `LICENSE`), where `<key>` names the version, Zig target, Zig version and
//!   build flags. It appears by atomic rename, under a lock, so concurrent
//!   builds from several worktrees build it once.
//!
//! Environment:
//! - `NENO_ZIG`: the Zig binary (default: `zig` on `PATH`, then `~/.local/bin/zig`).
//!   Its version must equal `.zig-version`.
//! - `NENO_LIBGHOSTTY_VT_DIR`: use this installed prefix instead of building.
//! - `NENO_CACHE_DIR`: the cache root.

use std::env;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

/// The pinned libghostty-vt release (tag `vt-1.1.0`). The SHA-256s come from
/// the release's `SHA256SUMS`, whose minisign signature was checked against
/// Ghostty's release key (in PACKAGING-LIBGHOSTTY.md) when the pin was set.
const VERSION: &str = "1.1.0";
const SOURCE_SHA256: &str = "e6bc7f1299b57c74c61fbf8d8a05cc102974d0a848731dae568bb7a362eee570";
const DEPS_SHA256: &str = "a4165a3ad16193a0740eb77d1b1379d43cfd90f42d42a89bf74ce21794eb5ac8";
const RELEASE_URL: &str = "https://release.files.ghostty.org/libghostty-vt";

/// Zig build flags. Changing them changes the cache key.
const OPTIMIZE: &str = "ReleaseFast";
const CPU: &str = "baseline";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    for var in [
        "NENO_ZIG",
        "NENO_LIBGHOSTTY_VT_DIR",
        "NENO_CACHE_DIR",
        "XDG_CACHE_HOME",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let workspace = manifest_dir.parent().unwrap().parent().unwrap();
    let recorded_license = workspace.join("licenses/libghostty-vt/LICENSE");
    println!("cargo:rerun-if-changed={}", recorded_license.display());
    println!(
        "cargo:rerun-if-changed={}",
        workspace.join(".zig-version").display()
    );

    let prefix = match env::var_os("NENO_LIBGHOSTTY_VT_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => cached_build(workspace),
    };

    check_license(&prefix.join("LICENSE"), &recorded_license);

    let lib_dir = prefix.join("lib");
    if !lib_dir.join("libghostty-vt.a").is_file() {
        fail(&format!("{} has no libghostty-vt.a", lib_dir.display()));
    }
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-lib=static=ghostty-vt");
    println!("cargo:include={}", prefix.join("include").display());
    println!("cargo:rustc-env=NENO_LIBGHOSTTY_VT_VERSION={VERSION}");
}

/// Returns the installed prefix for this target, building it if the cache
/// doesn't have it yet.
fn cached_build(workspace: &Path) -> PathBuf {
    let zig_target = zig_target(&env::var("TARGET").unwrap());
    let pinned_zig = fs::read_to_string(workspace.join(".zig-version"))
        .unwrap_or_else(|e| fail(&format!("reading .zig-version: {e}")))
        .trim()
        .to_owned();
    let zig = find_zig();
    let zig_version = command_output(Command::new(&zig).arg("version"));
    if zig_version != pinned_zig {
        fail(&format!(
            "{} is Zig {zig_version}, but .zig-version pins {pinned_zig}; install it or set NENO_ZIG",
            zig.display()
        ));
    }

    let cache = cache_root();
    let key = format!("{VERSION}-{zig_target}-zig{zig_version}-{OPTIMIZE}-{CPU}");
    let builds = cache.join("libghostty-vt");
    let prefix = builds.join(&key);
    if prefix.join("lib/libghostty-vt.a").is_file() {
        return prefix;
    }

    create_dir(&builds);
    let lock = File::create(builds.join(format!("{key}.lock")))
        .unwrap_or_else(|e| fail(&format!("creating the build lock: {e}")));
    lock.lock()
        .unwrap_or_else(|e| fail(&format!("locking the build: {e}")));
    // Another build may have filled the cache while this one waited.
    if prefix.join("lib/libghostty-vt.a").is_file() {
        return prefix;
    }

    let downloads = cache.join("downloads");
    create_dir(&downloads);
    let source = download(
        &downloads,
        &format!("libghostty-vt-{VERSION}.tar.gz"),
        SOURCE_SHA256,
    );
    let deps = download(
        &downloads,
        &format!("libghostty-vt-{VERSION}-deps.tar.gz"),
        DEPS_SHA256,
    );

    let work = builds.join(format!("{key}.tmp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    create_dir(&work);
    for tarball in [&source, &deps] {
        run(Command::new("tar")
            .arg("-xzf")
            .arg(tarball)
            .arg("-C")
            .arg(&work));
    }
    let source_dir = work.join(format!("libghostty-vt-{VERSION}"));
    let deps_dir = work.join(format!("libghostty-vt-{VERSION}-deps"));
    let install = work.join("prefix");
    let jobs = env::var("NUM_JOBS").unwrap_or_else(|_| "4".into());
    // `--system` needs a new, empty global cache (PACKAGING-LIBGHOSTTY.md).
    run(Command::new(&zig)
        .current_dir(&source_dir)
        .env("ZIG_GLOBAL_CACHE_DIR", work.join("zig-global-cache"))
        .arg("build")
        .arg("--prefix")
        .arg(&install)
        .arg("--system")
        .arg(&deps_dir)
        .arg(format!("-Doptimize={OPTIMIZE}"))
        .arg(format!("-Dcpu={CPU}"))
        .arg(format!("-Dtarget={zig_target}"))
        .arg(format!("-j{jobs}")));
    copy(&source_dir.join("LICENSE"), &install.join("LICENSE"));
    copy(
        &source_dir.join("deps/libghostty-vt-third-party.json"),
        &install.join("third-party.json"),
    );
    fs::rename(&install, &prefix)
        .unwrap_or_else(|e| fail(&format!("moving the build into {}: {e}", prefix.display())));
    let _ = fs::remove_dir_all(&work);
    prefix
}

/// Maps a Rust target to the Zig target libghostty-vt is built for.
fn zig_target(rust_target: &str) -> &'static str {
    match rust_target {
        "x86_64-unknown-linux-musl" => "x86_64-linux-musl",
        // The Client's glibc baseline (spec: dynamic glibc 2.34).
        "x86_64-unknown-linux-gnu" => "x86_64-linux-gnu.2.34",
        other => fail(&format!("neno-vt has no libghostty-vt build for {other}")),
    }
}

fn find_zig() -> PathBuf {
    if let Some(zig) = env::var_os("NENO_ZIG") {
        return PathBuf::from(zig);
    }
    if Command::new("zig").arg("version").output().is_ok() {
        return PathBuf::from("zig");
    }
    let home_zig = env::var_os("HOME").map(|home| Path::new(&home).join(".local/bin/zig"));
    match home_zig {
        Some(zig) if zig.is_file() => zig,
        _ => fail("Zig not found: install the version in .zig-version or set NENO_ZIG"),
    }
}

fn cache_root() -> PathBuf {
    if let Some(dir) = env::var_os("NENO_CACHE_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = env::var_os("XDG_CACHE_HOME").filter(|d| !d.is_empty()) {
        return Path::new(&dir).join("neno");
    }
    match env::var_os("HOME") {
        Some(home) => Path::new(&home).join(".cache/neno"),
        None => fail("no cache directory: set NENO_CACHE_DIR"),
    }
}

/// Returns `dir/name`, downloading it first if it isn't there. The file only
/// appears under its final name once its SHA-256 matches.
fn download(dir: &Path, name: &str, sha256: &str) -> PathBuf {
    let path = dir.join(name);
    if path.is_file() && file_sha256(&path) == sha256 {
        return path;
    }
    let partial = dir.join(format!("{name}.part-{}", std::process::id()));
    run(Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--retry",
            "3",
        ])
        .arg("--output")
        .arg(&partial)
        .arg(format!("{RELEASE_URL}/{VERSION}/{name}")));
    let actual = file_sha256(&partial);
    if actual != sha256 {
        let _ = fs::remove_file(&partial);
        fail(&format!("{name} has SHA-256 {actual}, expected {sha256}"));
    }
    fs::rename(&partial, &path).unwrap_or_else(|e| fail(&format!("saving {name}: {e}")));
    path
}

fn file_sha256(path: &Path) -> String {
    let mut file = File::open(path).unwrap_or_else(|e| fail(&format!("{}: {e}", path.display())));
    let mut hasher = Sha256::new();
    let mut buf = vec![0; 1 << 16];
    loop {
        let n = file
            .read(&mut buf)
            .unwrap_or_else(|e| fail(&format!("{}: {e}", path.display())));
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A new pin must have its licence reviewed: the built library's LICENSE must
/// match the copy recorded for the release notices.
fn check_license(built: &Path, recorded: &Path) {
    let read = |p: &Path| fs::read(p).unwrap_or_else(|e| fail(&format!("{}: {e}", p.display())));
    if read(built) != read(recorded) {
        fail(&format!(
            "libghostty-vt's LICENSE differs from {}: review the new licence and update licenses/",
            recorded.display()
        ));
    }
}

fn create_dir(dir: &Path) {
    fs::create_dir_all(dir).unwrap_or_else(|e| fail(&format!("{}: {e}", dir.display())));
}

fn copy(from: &Path, to: &Path) {
    fs::copy(from, to).unwrap_or_else(|e| fail(&format!("{}: {e}", from.display())));
}

fn run(command: &mut Command) {
    let status = command
        .status()
        .unwrap_or_else(|e| fail(&format!("running {command:?}: {e}")));
    if !status.success() {
        fail(&format!("{command:?} failed: {status}"));
    }
}

fn command_output(command: &mut Command) -> String {
    let output = command
        .output()
        .unwrap_or_else(|e| fail(&format!("running {command:?}: {e}")));
    if !output.status.success() {
        fail(&format!("{command:?} failed: {}", output.status));
    }
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn fail(message: &str) -> ! {
    eprintln!("neno-vt build: {message}");
    std::process::exit(1);
}
