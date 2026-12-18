//! `cargo xtask ci display`: the platform smoke tests on real
//! display servers, in the AlmaLinux 9 display image
//! (`tools/images/display-almalinux-9`): Xvfb for X11, Weston for Wayland.
//!
//! The tests are neno-platform's display tests ([`DISPLAY_TESTS`]), built
//! in the builder image (so they run on AlmaLinux 9 wherever this runs)
//! into `target/display-tests/` and run by the image's `run-tests.sh`,
//! which starts the display servers the tests don't start themselves.
//! What they cover, and what is left to people on real desktops, is in
//! `docs/release-checklist.md`.

use std::path::PathBuf;

use crate::package::{Image, Mount, build_tests};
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

/// `cargo xtask ci display [--test NAME]...`: builds the display tests (or
/// those named) and runs them in the display image.
pub fn ci_display(args: &[&str]) -> Result<(), String> {
    let named = crate::option_value(args, "--test");
    for name in &named {
        if !DISPLAY_TESTS.contains(name) {
            return Err(format!(
                "{name} isn't a display test (they are {})",
                DISPLAY_TESTS.join(", ")
            ));
        }
    }
    let tests: Vec<&str> = if named.is_empty() {
        DISPLAY_TESTS.to_vec()
    } else {
        named
    };
    let build_dir = target_dir().join("display-tests");
    let executables = build_tests("neno-platform", &tests, &build_dir)?;
    let image = Image::build(DISPLAY_IMAGE)?;
    let script = workspace_root().join(DISPLAY_IMAGE).join("run-tests.sh");
    let mut paths: Vec<String> = Vec::new();
    for test in &tests {
        let (_, executable) = executables
            .iter()
            .find(|(name, _)| name == test)
            .expect("build_tests checked");
        paths.push(executable.display().to_string());
    }
    // Writable: tests write into their CARGO_TARGET_TMPDIR there.
    let mut mounts = vec![
        Mount::rw(&build_dir),
        Mount::at(&script, "/run-tests.sh", true),
    ];
    // Cargo may put test executables outside the target directory (a
    // build directory of its own).
    let mut dirs: Vec<PathBuf> = executables
        .iter()
        .filter_map(|(_, path)| path.parent().map(PathBuf::from))
        .filter(|dir| !dir.starts_with(&build_dir))
        .collect();
    dirs.sort();
    dirs.dedup();
    mounts.extend(dirs.iter().map(|dir| Mount::ro(dir)));
    let mut args: Vec<&str> = vec!["sh", "/run-tests.sh"];
    args.extend(paths.iter().map(String::as_str));
    run(&mut image.command(&mounts, &args))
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
