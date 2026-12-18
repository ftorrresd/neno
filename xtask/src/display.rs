//! `cargo xtask ci display`: the tests that need a display, on real
//! display servers in the AlmaLinux 9 display image
//! (`tools/images/display-almalinux-9`): Xvfb for X11, Weston for Wayland.
//!
//! The tests are neno-platform's display tests ([`DISPLAY_TESTS`]) and
//! neno's own ([`NENO_DISPLAY_TEST`], which also needs a container Host),
//! built in the builder image (so they run on AlmaLinux 9 wherever this
//! runs) into `target/display-tests/` and run by the image's
//! `run-tests.sh`, which starts the display servers the tests don't start
//! themselves. neno's test starts its Host through `podman-remote` in the
//! image, talking to a `podman system service` this starts on the machine,
//! and reaches it over the machine's network. What they cover, and what is
//! left to people on real desktops, is in `docs/release-checklist.md`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::package::{Image, Mount, Network, build_tests};
use crate::{run, target_dir, workspace_root};

/// The display image's definition, relative to the workspace.
pub const DISPLAY_IMAGE: &str = "tools/images/display-almalinux-9";

/// neno-platform's display tests that run without a desktop. Not
/// `title_bar`: maximising needs a window manager.
pub const DISPLAY_TESTS: &[&str] = &[
    "display",
    "clipboard",
    "x11_input",
    "x11_drop",
    "x11_expose",
    "x11_image_paste",
    "wayland_smoke",
];

/// neno's display test (`cargo test -p neno --test display`), as
/// `--test` names it: a window on a live Session on a container Host.
pub const NENO_DISPLAY_TEST: &str = "neno-display";

/// Where the machine's podman socket is in the display container.
const PODMAN_SOCKET_DIR: &str = "/run/neno-podman";

/// `cargo xtask ci display [--test NAME]...`: builds the display tests (or
/// those named) and runs them in the display image.
pub fn ci_display(args: &[&str]) -> Result<(), String> {
    let named = crate::option_value(args, "--test");
    for name in &named {
        if !DISPLAY_TESTS.contains(name) && *name != NENO_DISPLAY_TEST {
            return Err(format!(
                "{name} isn't a display test (they are {}, {NENO_DISPLAY_TEST})",
                DISPLAY_TESTS.join(", ")
            ));
        }
    }
    let platform: Vec<&str> = if named.is_empty() {
        DISPLAY_TESTS.to_vec()
    } else {
        named
            .iter()
            .copied()
            .filter(|name| DISPLAY_TESTS.contains(name))
            .collect()
    };
    let neno = named.is_empty() || named.contains(&NENO_DISPLAY_TEST);
    let build_dir = target_dir().join("display-tests");
    let image = Image::build(DISPLAY_IMAGE)?;
    let script = workspace_root().join(DISPLAY_IMAGE).join("run-tests.sh");
    let mut failures = Vec::new();
    if !platform.is_empty() {
        let executables = build_tests("neno-platform", &platform, &build_dir)?;
        let paths: Vec<PathBuf> = platform
            .iter()
            .map(|test| executable(&executables, test))
            .collect();
        let mut mounts = test_mounts(&build_dir, &script, &paths);
        // Writable: tests write into their CARGO_TARGET_TMPDIR there.
        mounts.push(Mount::rw(&build_dir));
        let mut args: Vec<String> = vec!["sh".into(), "/run-tests.sh".into()];
        args.extend(paths.iter().map(|path| path.display().to_string()));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        if let Err(error) = run(&mut image.command(&mounts, &args)) {
            failures.push(error);
        }
    }
    if neno && let Err(error) = neno_display(&image, &build_dir, &script) {
        failures.push(error);
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// Runs neno's display test in the display image against a container Host.
fn neno_display(image: &Image, build_dir: &Path, script: &Path) -> Result<(), String> {
    let server = crate::build_server(None)?;
    let server = server
        .canonicalize()
        .map_err(|e| format!("{}: {e}", server.display()))?;
    let executables = build_tests("neno", &["display"], build_dir)?;
    let test = executable(&executables, "display");
    // A short path: a Unix socket's path holds at most 107 bytes.
    let service = PodmanService::start(
        &std::env::temp_dir().join(format!("neno-podman-{}", std::process::id())),
    )?;
    let canonical = |path: PathBuf| {
        path.canonicalize()
            .map_err(|e| format!("{}: {e}", path.display()))
    };
    let hosts = canonical(workspace_root().join("tests/hosts"))?;
    // neno-test-hosts finds them as `<its manifest dir>/../../tests/hosts`,
    // which needs its directory there too.
    let test_hosts = canonical(workspace_root().join("crates/neno-test-hosts"))?;
    let mut mounts = test_mounts(build_dir, script, std::slice::from_ref(&test));
    mounts.extend([
        Mount::rw(build_dir),
        Mount::ro(&server),
        // The test builds the Host's image from its definition if the
        // machine hasn't got it, at the path it was built with.
        Mount::ro(&hosts),
        Mount::ro(&test_hosts),
        Mount::at(service.dir(), PODMAN_SOCKET_DIR, false),
    ]);
    let server_bin = format!("NENO_SERVER_BIN={}", server.display());
    let container_host = format!("CONTAINER_HOST=unix://{PODMAN_SOCKET_DIR}/podman.sock");
    let test = format!("neno:{}", test.display());
    let args = [
        "env",
        "NENO_CONTAINER_TESTS=1",
        &server_bin,
        &container_host,
        "sh",
        "/run-tests.sh",
        &test,
    ];
    run(&mut image.command_on(Network::Host, &mounts, &args))
}

fn executable(executables: &[(String, PathBuf)], test: &str) -> PathBuf {
    executables
        .iter()
        .find(|(name, _)| name == test)
        .map(|(_, path)| path.clone())
        .expect("build_tests checked")
}

/// The script, and the directories outside `build_dir` that Cargo put
/// test executables in (a build directory of its own).
fn test_mounts(build_dir: &Path, script: &Path, executables: &[PathBuf]) -> Vec<Mount> {
    let mut dirs: Vec<PathBuf> = executables
        .iter()
        .filter_map(|path| path.parent().map(PathBuf::from))
        .filter(|dir| !dir.starts_with(build_dir))
        .collect();
    dirs.sort();
    dirs.dedup();
    let mut mounts = vec![Mount::at(script, "/run-tests.sh", true)];
    mounts.extend(dirs.iter().map(|dir| Mount::ro(dir)));
    mounts
}

/// `podman system service` on a socket of its own, stopped when dropped.
struct PodmanService {
    child: Child,
    dir: PathBuf,
}

impl PodmanService {
    fn start(dir: &Path) -> Result<PodmanService, String> {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let socket = dir.join("podman.sock");
        let child = Command::new("podman")
            .args(["system", "service", "--time=0"])
            .arg(format!("unix://{}", socket.display()))
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| format!("running podman system service: {e}"))?;
        let mut service = PodmanService {
            child,
            dir: dir.to_owned(),
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        while !socket.exists() {
            let exited = matches!(service.child.try_wait(), Ok(Some(_)));
            if exited || Instant::now() > deadline {
                return Err(format!(
                    "podman system service made no {}",
                    socket.display()
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(service)
    }

    fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for PodmanService {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use crate::package::test_executables;

    #[test]
    fn test_executables_come_from_cargos_messages() {
        let messages = r#"{"reason":"compiler-artifact","target":{"kind":["lib"],"name":"neno_platform"},"executable":null}
{"reason":"compiler-artifact","target":{"kind":["test"],"name":"wayland_smoke"},"executable":"/t/debug/deps/wayland_smoke-0123abcd"}
{"reason":"build-finished","success":true}"#;
        assert_eq!(
            test_executables(messages),
            [(
                "wayland_smoke".to_owned(),
                std::path::PathBuf::from("/t/debug/deps/wayland_smoke-0123abcd")
            )]
        );
    }
}
