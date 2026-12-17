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

impl Sandbox {
    /// Writes the config file at its default place and returns its path.
    fn write_config(&self, text: &str) -> PathBuf {
        let path = self.home.join(".config/neno/config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }
}

#[test]
fn config_check_accepts_a_valid_file() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config(
        "# My Hosts\n[hosts.dev]\n\n[hosts.web]\naddress = \"web.example.com\"\nport = 2222\n",
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("{}: no problems found\n", path.display())
    );
}

#[test]
fn config_check_reports_every_error_with_its_line_and_column() {
    let sandbox = Sandbox::new();
    let path = sandbox
        .write_config("[hosts.web]\nport = 0\nhostname = \"web\"\n\n[hosts.\"my server\"]\n");

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let path = path.display();
    assert_eq!(
        stdout(&output),
        format!(
            "{path}:2:8: error: hosts.web.port: invalid value: integer `0`, expected a port number from 1 to 65535\n\
             {path}:3:1: error: hosts.web.hostname: unknown field `hostname`, expected one of `address`, `user`, `port`, `identity-file`\n\
             {path}:5:8: error: hosts.\"my server\": this name isn't a host name or ~/.ssh/config alias, so the Host needs an `address`\n"
        )
    );
}

#[test]
fn config_check_reports_a_syntax_error() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config("[hosts.web]\naddress = web\n");

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = stdout(&output);
    assert!(
        report.starts_with(&format!("{}:2:11: error: ", path.display())),
        "{report}"
    );
    assert_eq!(report.lines().count(), 1, "{report}");
}

#[test]
fn config_check_without_a_config_file_means_defaults() {
    let sandbox = Sandbox::new();

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!(
            "{} doesn't exist: neno uses its defaults\n",
            sandbox.home.join(".config/neno/config.toml").display()
        )
    );
}

#[test]
fn config_check_checks_the_file_it_is_given() {
    let sandbox = Sandbox::new();
    sandbox.write_config("not valid = = =\n");
    let other = sandbox.home.join("example.toml");
    std::fs::write(&other, "[hosts.dev]\n").unwrap();

    let output = run(&mut sandbox.neno(&["config", "check", other.to_str().unwrap()]));
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("{}: no problems found\n", other.display())
    );

    let missing = sandbox.home.join("missing.toml");
    let output = run(&mut sandbox.neno(&["config", "check", missing.to_str().unwrap()]));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains(&format!("cannot read {}", missing.display())),
        "{error}"
    );
}

#[test]
fn config_schema_prints_the_config_files_json_schema() {
    let sandbox = Sandbox::new();

    let output = run(&mut sandbox.neno(&["config", "schema"]));

    assert!(output.status.success(), "{output:?}");
    let schema: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(schema, neno_client_core::config::schema());
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert!(schema["properties"]["hosts"].is_object());
}
