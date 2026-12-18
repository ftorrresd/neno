//! Running the real `neno` binary (Seam 3) with no display and its own
//! home directory.

// Each test binary uses its own share of these helpers.
#![allow(dead_code)]

pub mod keys;
pub mod local;
pub mod window;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A private home directory; XDG variables are set only where a test says.
pub struct Sandbox {
    _dir: tempfile::TempDir,
    pub home: PathBuf,
}

impl Sandbox {
    pub fn new() -> Sandbox {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        Sandbox { _dir: dir, home }
    }

    /// `neno ARGS` with this home, no XDG variables and no display.
    pub fn neno(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_neno"));
        command
            .args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        command
    }

    /// The folder of the config file: `~/.config/neno`.
    pub fn config_dir(&self) -> PathBuf {
        self.home.join(".config/neno")
    }

    /// Writes the config file at its default place and returns its path.
    pub fn write_config(&self, text: &str) -> PathBuf {
        self.write_in_config_dir(Path::new("config.toml"), text)
    }

    /// Writes `path`, relative to the home directory (`.ssh/config`), and
    /// returns its full path.
    pub fn write_home_file(&self, path: &str, text: &str) -> PathBuf {
        let path = self.home.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    /// Writes `path`, relative to the config file's folder, and returns
    /// its full path.
    pub fn write_in_config_dir(&self, path: &Path, text: &str) -> PathBuf {
        let path = self.config_dir().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }
}

pub fn run(command: &mut Command) -> Output {
    command.output().expect("neno runs")
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}
