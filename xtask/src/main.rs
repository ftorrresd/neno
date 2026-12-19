//! Build chores and CI checks: `cargo xtask <command>`.
//!
//! Every CI job in `.github/workflows/ci.yml` runs one `cargo xtask ci <job>`
//! command, so each check can be run locally the same way.

mod checklist;
mod compat;
mod display;
mod elf;
mod fuzz;
mod licenses;
mod package;
mod perf;
mod smoke;
mod toolchains;
mod walkthrough;

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const SERVER_TARGET: &str = "x86_64-unknown-linux-musl";

/// The Release ID of the older `neno-server` that `ci compat` builds for the
/// tests of Releases side by side: the same tree with another
/// identity, older than the default `<version>-dev` and within the
/// Client's floor (`0.0.1-0`).
const OLDER_RELEASE_ID: &str = "0.0.1-0.older";

/// The libghostty-vt snapshot format the older Release claims:
/// it stands in for a Release built on another libghostty-vt, so it and
/// this tree's Clients sync through plain terminal output, and this tree's
/// `neno-server` can't read its saved snapshots without its own binary.
const OLDER_SNAPSHOT_FORMAT: &str = "ghostty-vt-1.0.0-older/snapshot-v1";

const USAGE: &str = "\
usage: cargo xtask <command>

commands:
  build-server [--release-id ID] [--snapshot-format F]
                                   build the static neno-server (release, musl);
                                   with an ID, in a target directory of its own
                                   (target/release-ids/ID), so Releases coexist;
                                   with a format, claiming that libghostty-vt
                                   snapshot format (tests only)
  golden [--update]                check the golden images (the renderer's and
                                   the app's); --update rewrites them (review
                                   the PNG diff)
  fuzz [--seconds N] [TARGET...]   run the fuzz targets (all, or those named) for
                                   N seconds each (default 60); installs cargo-fuzz
  licenses [--release-id ID]       print the LICENSES file a release would carry
                                   (checks that every crate can be shipped and
                                   licenses/ is complete)
  package [--release-id ID] [--out DIR]
                                   build a release (default ID <version>-dev) into
                                   target/package/ID in the AlmaLinux 9 builder
                                   image (needs podman), then check-release it
  check-release DIR                the packaging checks of a release: hashes,
                                   manifest, the embedded neno-server, release IDs,
                                   licence notices, ELF audits
  smoke DIR                        run a release under Xvfb and headless Weston
                                   (AlmaLinux 9 image) and trace every library it
                                   loads; the record goes to DIR.smoke/dlopen.txt
  checklist new ID                 start the results of the manual release checklist
                                   (docs/release-checklist.md) for Release ID, in
                                   docs/releases/ID.md
  checklist check [FILE...]        check that results files (default: all in
                                   docs/releases/) record every item on every desktop
  ci test                          cargo test --workspace (no containers, no display)
  audit-elf (--client|--server) FILE [--debug FILE] [--all]
                                   the release ELF audit of one executable (with
                                   its debug file when stripped); --all also lists
                                   the code allowed beyond the x86-64 baseline
  ci static-server [--release-id ID]
                                   build neno-server and audit it (fully static,
                                   x86-64 baseline)
  ci hosts [--server-bin PATH] [--distro NAME]...
                                   run the container Host tests: neno-server on
                                   every Host image, and the Client core over SSH
                                   (builds the images; needs podman). --distro
                                   keeps only the tests named after that distro
  ci compat [--server-bin PATH] [--older-server-bin PATH]
            [--release REVISION=ID]... [--distro NAME]...
                                   the compatibility matrix: the tests of Releases
                                   side by side against this tree built as an older
                                   Release (ID 0.0.1-0.older, another snapshot
                                   format) and against the oldest and newest
                                   supported release tags (v<version>), each built
                                   from its tag; --release names revisions to use
                                   instead of the tags
  ci fuzz [--seconds N]            run every fuzz target for N seconds (default 60)
  ci perf [--sizes-only]           measure the spec's performance budgets on
                                   release builds and report each against its
                                   budget (needs podman, Xvfb and strip; see
                                   docs/performance.md); --sizes-only measures
                                   just the binary sizes
  ci release [--release-id ID | --tag TAG]
                                   package, check-release and smoke a release, then
                                   copy the executables a GitHub release carries
                                   into DIR.published beside its directory; a
                                   release tag v<version> gives the ID <version>
                                   and must name the workspace's version
  ci display [--test NAME]...      the display tests (or those named): neno-platform's
                                   smoke tests (keys, layouts, compose, IME, clipboard
                                   text and images, file drops) and neno's window on
                                   a container Host (neno-display), under Xvfb and
                                   Weston, built in the builder image and run in the
                                   AlmaLinux 9 display image (podman)
  ci walkthrough [--distro NAME]... [--screens DIR]
                                   the live walkthrough: a release neno with the
                                   server embedded, on a private Xvfb against
                                   container Hosts, driven through XTEST and XDND,
                                   with screenshots (every step on almalinux-9,
                                   steps 1-3 on other distros named); needs
                                   podman and Xvfb here
";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["build-server", rest @ ..] => {
            let format = option_value(rest, "--snapshot-format").first().copied();
            build_server_claiming(release_id(rest), format)
                .map(|path| println!("{}", path.display()))
        }
        ["golden"] => golden(false),
        ["golden", "--update"] => golden(true),
        ["ci", "test"] => ci_test(),
        ["ci", "static-server", rest @ ..] => ci_static_server(release_id(rest)),
        ["ci", "hosts", rest @ ..] => ci_hosts(rest),
        ["ci", "compat", rest @ ..] => compat::ci_compat(rest),
        ["fuzz", rest @ ..] => fuzz::fuzz(rest),
        ["ci", "fuzz", rest @ ..] => fuzz::ci_fuzz(rest),
        ["ci", "perf", rest @ ..] => perf::ci_perf(rest),
        ["audit-elf", rest @ ..] => audit_elf(rest),
        ["licenses", rest @ ..] => print_licenses(release_id(rest)),
        ["package", rest @ ..] => package::package(rest).map(|dir| println!("{}", dir.display())),
        ["check-release", dir] => package::check_release(Path::new(dir)),
        ["smoke", dir] => smoke::smoke(Path::new(dir)),
        ["checklist", rest @ ..] => checklist::checklist(rest),
        ["ci", "display", rest @ ..] => display::ci_display(rest),
        ["ci", "walkthrough", rest @ ..] => walkthrough::ci_walkthrough(rest),
        ["ci", "release", rest @ ..] => package::ci_release(rest),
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

/// Runs the golden-image tests: neno-render's (the terminal's and the
/// widgets') and the app's (a window's Theme, against a local Session),
/// rewriting the images when `update` is set.
fn golden(update: bool) -> Result<(), String> {
    let mut render = cargo();
    render.args([
        "test",
        "--package",
        "neno-render",
        "--test",
        "golden",
        "--test",
        "ui_golden",
        "--test",
        "golden_selection",
    ]);
    // The app's draw a Session on a `neno-server` cargo builds.
    let mut server = cargo();
    server.args(["build", "--package", "neno-server"]);
    let mut app = cargo();
    app.args([
        "test",
        "--package",
        "neno",
        "--test",
        "connection",
        "--test",
        "palette",
        "--test",
        "recipes",
        "--test",
        "windows",
        "--test",
        "control",
        "--test",
        "theme_picker",
        "--",
        "golden",
    ]);
    for command in [&mut render, &mut app] {
        if update {
            command.env("NENO_UPDATE_GOLDEN", "1");
        }
    }
    run(&mut render)?;
    run(&mut server)?;
    run(&mut app)
}

/// Builds the static `neno-server` and returns its path. A build with a
/// Release ID of its own goes to `target/release-ids/<ID>`, so builds of
/// different Releases don't overwrite each other.
fn build_server(release_id: Option<&str>) -> Result<PathBuf, String> {
    build_server_claiming(release_id, None)
}

/// [`build_server`], claiming `snapshot_format` as its libghostty-vt
/// snapshot format if given (`NENO_TEST_SNAPSHOT_FORMAT`, see
/// `neno_vt::snapshot_format`).
fn build_server_claiming(
    release_id: Option<&str>,
    snapshot_format: Option<&str>,
) -> Result<PathBuf, String> {
    let mut command = cargo();
    // Set or removed, so a build without it never keeps an earlier claim.
    match snapshot_format {
        Some(format) => command.env("NENO_TEST_SNAPSHOT_FORMAT", format),
        None => command.env_remove("NENO_TEST_SNAPSHOT_FORMAT"),
    };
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
/// The tests of Releases side by side are in `compat::COMPAT_TESTS`.
const CONTAINER_TESTS: &[(&str, &str)] = &[
    ("neno-test-hosts", "hosts"),
    ("neno-client-core", "ssh"),
    ("neno-client-core", "install"),
    ("neno-client-core", "ssh_config"),
    ("neno-server", "hosts_session"),
    ("neno-client-core", "auth"),
    ("neno-client-core", "sessions"),
    ("neno-client-core", "transfers"),
    ("neno-client-core", "reconnect"),
    ("neno-server", "doctor_hosts"),
    ("neno-client-core", "diagnostics"),
    ("neno", "doctor_hosts"),
    // Also needs a display (NENO_DISPLAY_TESTS=1), so `ci hosts` skips it:
    // `ci display` runs it (`display::NENO_DISPLAY_TEST`).
    ("neno", "display"),
    ("neno-server", "hosts_zsh"),
    ("neno-client-core", "recipe_commands"),
    ("neno-client-core", "recipe_opening"),
    ("neno", "login_hosts"),
    ("neno-client-core", "alerts"),
    ("neno-client-core", "system_ssh"),
];

/// Runs the container Host tests ([`CONTAINER_TESTS`]) against a static
/// `neno-server` (`NENO_SERVER_BIN`).
fn ci_hosts(args: &[&str]) -> Result<(), String> {
    let server = match option_value(args, "--server-bin").first() {
        Some(path) => PathBuf::from(path),
        None => build_server(None)?,
    };
    // A server downloaded from another CI job has lost its mode.
    let server = executable(&server)?;
    let distros = option_value(args, "--distro");
    run_container_tests(CONTAINER_TESTS, &server, None, &distros)
}

/// `path`, absolute and executable (a downloaded CI artifact loses its
/// mode).
pub(crate) fn executable(path: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let path = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mode = std::fs::metadata(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .permissions()
        .mode();
    if mode & 0o111 != 0o111 {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode | 0o755))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(path)
}

/// Runs container test targets against `server` (and `older`, the older
/// Release of the tests of Releases side by side), keeping only the tests
/// named after `distros` if any are given.
fn run_container_tests(
    tests: &[(&str, &str)],
    server: &Path,
    older: Option<&Path>,
    distros: &[&str],
) -> Result<(), String> {
    for (package, test) in tests {
        let mut command = cargo();
        command
            .args(["test", "--package", package, "--test", test, "--"])
            .env("NENO_CONTAINER_TESTS", "1")
            .env("NENO_SERVER_BIN", server);
        if let Some(older) = older {
            command.env("NENO_OLDER_SERVER_BIN", older);
        }
        // Per-distro tests are named after the distro, with `_` for `-` and `.`.
        for distro in distros {
            command.arg(distro.replace(['-', '.'], "_"));
        }
        run(&mut command)?;
    }
    Ok(())
}
