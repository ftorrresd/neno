//! Build chores and CI checks: `cargo xtask <command>`.
//!
//! Every CI job in `.github/workflows/ci.yml` runs one `cargo xtask ci <job>`
//! command, so each check can be run locally the same way.

mod elf;
mod fuzz;
mod licenses;
mod toolchains;

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const SERVER_TARGET: &str = "x86_64-unknown-linux-musl";

/// The Release ID of the older `neno-server` that `ci hosts` builds for the
/// tests of Releases side by side (ticket 17): the same tree with another
/// identity, older than the default `<version>-dev` and within the
/// Client's floor (`0.1.0-0`).
const OLDER_RELEASE_ID: &str = "0.1.0-0.older";

const USAGE: &str = "\
usage: cargo xtask <command>

commands:
  build-server [--release-id ID]   build the static neno-server (release, musl);
                                   with an ID, in a target directory of its own
                                   (target/release-ids/ID), so Releases coexist
  golden [--update]                check the renderer's golden images; --update
                                   rewrites them (review the PNG diff)
  fuzz [--seconds N] [TARGET...]   run the fuzz targets (all, or those named) for
                                   N seconds each (default 60); installs cargo-fuzz
  licenses [--release-id ID]       print the LICENSES file a release would carry
                                   (checks that every crate can be shipped and
                                   licenses/ is complete)
  ci test                          cargo test --workspace (no containers, no display)
  audit-elf (--client|--server) FILE [--debug FILE] [--all]
                                   the release ELF audit of one executable (with
                                   its debug file when stripped); --all also lists
                                   the code allowed beyond the x86-64 baseline
  ci static-server [--release-id ID]
                                   build neno-server and audit it (fully static,
                                   x86-64 baseline)
  ci hosts [--server-bin PATH] [--older-server-bin PATH] [--distro NAME]...
                                   run the container Host tests: neno-server on
                                   every Host image, and the Client core over SSH
                                   (builds the images; needs podman). --distro
                                   keeps only the tests named after that distro.
                                   Also builds an older Release (ID 0.1.0-0.older)
                                   for the tests of Releases side by side
  ci fuzz [--seconds N]            run every fuzz target for N seconds (default 60)
";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["build-server", rest @ ..] => {
            build_server(release_id(rest)).map(|path| println!("{}", path.display()))
        }
        ["golden"] => golden(false),
        ["golden", "--update"] => golden(true),
        ["ci", "test"] => ci_test(),
        ["ci", "static-server", rest @ ..] => ci_static_server(release_id(rest)),
        ["ci", "hosts", rest @ ..] => ci_hosts(rest),
        ["fuzz", rest @ ..] => fuzz::fuzz(rest),
        ["ci", "fuzz", rest @ ..] => fuzz::ci_fuzz(rest),
        ["audit-elf", rest @ ..] => audit_elf(rest),
        ["licenses", rest @ ..] => print_licenses(release_id(rest)),
        _ => Err(USAGE.to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("xtask: {message}");
            ExitCode::FAILURE
        }
    }
}

fn release_id<'a>(args: &[&'a str]) -> Option<&'a str> {
    option_value(args, "--release-id").into_iter().next()
}

/// Every value given for `--name VALUE`.
fn option_value<'a>(args: &[&'a str], name: &str) -> Vec<&'a str> {
    args.windows(2)
        .filter(|pair| pair[0] == name)
        .map(|pair| pair[1])
        .collect()
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned()
}

fn cargo() -> Command {
    let mut command = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    command.current_dir(workspace_root());
    command
}

fn run(command: &mut Command) -> Result<(), String> {
    eprintln!("xtask: running {command:?}");
    let status = command
        .status()
        .map_err(|e| format!("running {command:?}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{command:?} failed: {status}"))
    }
}

/// Runs neno-render's golden-image tests (the terminal's and the
/// widgets'), rewriting the images when `update` is set.
fn golden(update: bool) -> Result<(), String> {
    let mut command = cargo();
    command.args([
        "test",
        "--package",
        "neno-render",
        "--test",
        "golden",
        "--test",
        "ui_golden",
    ]);
    if update {
        command.env("NENO_UPDATE_GOLDEN", "1");
    }
    run(&mut command)
}

/// Builds the static `neno-server` and returns its path. A build with a
/// Release ID of its own goes to `target/release-ids/<ID>`, so builds of
/// different Releases don't overwrite each other.
fn build_server(release_id: Option<&str>) -> Result<PathBuf, String> {
    let mut command = cargo();
    let mut target_dir = target_dir();
    if let Some(id) = release_id {
        target_dir = target_dir.join("release-ids").join(id);
        command.env("CARGO_TARGET_DIR", &target_dir);
    }
    command.args([
        "build",
        "--release",
        "--package",
        "neno-server",
        "--target",
        SERVER_TARGET,
    ]);
    if let Some(id) = release_id {
        command.env("NENO_RELEASE_ID", id);
    }
    run(&mut command)?;
    Ok(target_dir.join(SERVER_TARGET).join("release/neno-server"))
}

fn target_dir() -> PathBuf {
    match env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => workspace_root().join(dir),
        None => workspace_root().join("target"),
    }
}

fn ci_test() -> Result<(), String> {
    run(cargo().args(["test", "--workspace"]))
}

fn ci_static_server(release_id: Option<&str>) -> Result<(), String> {
    let server = build_server(release_id)?;
    let bytes = std::fs::read(&server).map_err(|e| format!("{}: {e}", server.display()))?;
    let problems = elf::audit(elf::Role::Server, &bytes, None, elf::DISPATCHED)?;
    if !problems.is_empty() {
        return Err(format!(
            "{} fails the ELF audit:\n  {}",
            server.display(),
            problems.join("\n  ")
        ));
    }
    if !contains(&bytes, b"mimalloc") {
        return Err(format!("{} does not link mimalloc", server.display()));
    }
    let output = Command::new(&server)
        .arg("version")
        .output()
        .map_err(|e| format!("running {}: {e}", server.display()))?;
    if !output.status.success() {
        return Err(format!(
            "{} version failed: {}",
            server.display(),
            output.status
        ));
    }
    println!(
        "{}: fully static, x86-64 baseline, mimalloc, {:.1} MiB\n{}",
        server.display(),
        bytes.len() as f64 / (1024.0 * 1024.0),
        String::from_utf8_lossy(&output.stdout).trim_end()
    );
    Ok(())
}

/// `cargo xtask licenses [--release-id ID]`: the `LICENSES` file a release
/// would carry, after the same checks.
fn print_licenses(release_id: Option<&str>) -> Result<(), String> {
    let inventory = licenses::inventory()?;
    licenses::check_licenses_dir(&inventory.components)?;
    let id = release_id.map_or_else(
        || format!("{}-dev", env!("CARGO_PKG_VERSION")),
        str::to_owned,
    );
    let text = licenses::notices(&inventory, &id)?;
    use std::io::Write;
    let _ = std::io::stdout().write_all(text.as_bytes());
    Ok(())
}

/// `cargo xtask audit-elf (--client|--server) FILE [--debug FILE] [--all]`.
fn audit_elf(args: &[&str]) -> Result<(), String> {
    let (role, exe) = match args {
        ["--client", exe, ..] => (elf::Role::Client, *exe),
        ["--server", exe, ..] => (elf::Role::Server, *exe),
        _ => return Err(USAGE.to_owned()),
    };
    let read = |path: &str| std::fs::read(path).map_err(|e| format!("{path}: {e}"));
    let bytes = read(exe)?;
    let debug = option_value(args, "--debug")
        .first()
        .map(|path| read(path))
        .transpose()?;
    if args.contains(&"--all") {
        for finding in elf::instructions_beyond_baseline(&bytes, debug.as_deref())? {
            match elf::DISPATCHED
                .iter()
                .find(|d| d.matches(&finding.function))
            {
                Some(dispatched) => println!("allowed: {finding} ({})", dispatched.why),
                None => println!("{finding}"),
            }
        }
    }
    let problems = elf::audit(role, &bytes, debug.as_deref(), elf::DISPATCHED)?;
    if problems.is_empty() {
        println!("{exe}: passed the ELF audit");
        Ok(())
    } else {
        Err(format!("{exe}:\n  {}", problems.join("\n  ")))
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// The test targets that run against container Hosts: (package, test).
const CONTAINER_TESTS: &[(&str, &str)] = &[
    ("neno-test-hosts", "hosts"),
    ("neno-client-core", "ssh"),
    ("neno-client-core", "install"),
    ("neno-client-core", "ssh_config"),
    ("neno-server", "hosts_session"),
    ("neno-client-core", "auth"),
    ("neno-client-core", "sessions"),
    ("neno-client-core", "releases"),
    ("neno-client-core", "transfers"),
    ("neno-client-core", "reconnect"),
    ("neno-server", "doctor_hosts"),
    ("neno-client-core", "diagnostics"),
    ("neno", "doctor_hosts"),
    // Also needs a display (NENO_DISPLAY_TESTS=1); skipped without one.
    ("neno", "display"),
    ("neno-server", "hosts_zsh"),
];

/// Runs the container Host tests ([`CONTAINER_TESTS`]) against a static
/// `neno-server` (`NENO_SERVER_BIN`), with an older Release of it beside
/// (`NENO_OLDER_SERVER_BIN`).
fn ci_hosts(args: &[&str]) -> Result<(), String> {
    let server = match option_value(args, "--server-bin").first() {
        Some(path) => PathBuf::from(path),
        None => build_server(None)?,
    };
    let older = match option_value(args, "--older-server-bin").first() {
        Some(path) => PathBuf::from(path),
        None => build_server(Some(OLDER_RELEASE_ID))?,
    };
    let canonical = |path: PathBuf| {
        path.canonicalize()
            .map_err(|e| format!("{}: {e}", path.display()))
    };
    let server = canonical(server)?;
    let older = canonical(older)?;
    for (package, test) in CONTAINER_TESTS {
        let mut command = cargo();
        command
            .args(["test", "--package", package, "--test", test, "--"])
            .env("NENO_CONTAINER_TESTS", "1")
            .env("NENO_SERVER_BIN", &server)
            .env("NENO_OLDER_SERVER_BIN", &older);
        // Per-distro tests are named after the distro, with `_` for `-` and `.`.
        for distro in option_value(args, "--distro") {
            command.arg(distro.replace(['-', '.'], "_"));
        }
        run(&mut command)?;
    }
    Ok(())
}
