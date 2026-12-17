//! `neno config path|check|schema` (Seam 3): the real binary, run with no
//! display and its own home and XDG directories.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A private home directory; XDG variables are set only where a test says.
struct Sandbox {
    _dir: tempfile::TempDir,
    home: PathBuf,
}

impl Sandbox {
    fn new() -> Sandbox {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        Sandbox { _dir: dir, home }
    }

    /// `neno ARGS` with this home, no XDG variables and no display.
    fn neno(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_neno"));
        command
            .args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        command
    }
}

fn run(command: &mut Command) -> Output {
    command.output().expect("neno runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

#[test]
fn config_path_is_in_the_xdg_config_home() {
    let sandbox = Sandbox::new();
    let config_home = sandbox.home.join("xdg-config");

    let output = run(sandbox
        .neno(&["config", "path"])
        .env("XDG_CONFIG_HOME", &config_home));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("{}\n", config_home.join("neno/config.toml").display())
    );
}

#[test]
fn config_path_defaults_to_dot_config_in_the_home_directory() {
    let sandbox = Sandbox::new();

    let output = run(&mut sandbox.neno(&["config", "path"]));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        Path::new(stdout(&output).trim_end()),
        sandbox.home.join(".config/neno/config.toml")
    );
}
