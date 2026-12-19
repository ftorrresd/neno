//! `install.sh`, run by `sh` as a user runs it (by `dash`, Debian's and
//! Ubuntu's `sh`, where it is installed), against a fake release on disk: releases and their API records are `file://` URLs
//! (`NENO_RELEASES_URL`, `NENO_API_URL`), and fake `uname` and `getconf`
//! first on PATH stand in for other machines. The "Client" is a small
//! script that prints `neno <version>`, or fails.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sha2::{Digest as _, Sha256};

const ASSET: &str = "neno-linux-x86_64";

/// The SHA-256 a fake release's API record gives for the Client.
enum Digest {
    Right,
    Wrong,
    Missing,
}

struct Fake {
    root: tempfile::TempDir,
}

impl Fake {
    fn new() -> Self {
        let fake = Self {
            root: tempfile::tempdir().unwrap(),
        };
        for dir in ["home", "bin", "releases", "api/releases/tags"] {
            std::fs::create_dir_all(fake.path(dir)).unwrap();
        }
        executable(
            &fake.path("bin/uname"),
            "#!/bin/sh\ncase $1 in -s) echo \"${FAKE_OS:-Linux}\" ;; -m) echo \"${FAKE_ARCH:-x86_64}\" ;; *) exit 1 ;; esac\n",
        );
        executable(
            &fake.path("bin/getconf"),
            "#!/bin/sh\n[ \"$1\" = GNU_LIBC_VERSION ] && [ \"${FAKE_LIBC-glibc 2.39}\" ] || exit 1\necho \"${FAKE_LIBC-glibc 2.39}\"\n",
        );
        fake
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }

    /// The default install directory.
    fn bin_dir(&self) -> PathBuf {
        self.path("home/.local/bin")
    }

    /// A release `tag` whose Client prints `neno <version>`.
    fn release(&self, tag: &str, digest: Digest) -> String {
        let client = format!("#!/bin/sh\necho 'neno {}'\n", &tag[1..]);
        self.release_with(tag, &client, digest);
        client
    }

    /// A release `tag` whose Client is the script `client`, with its API
    /// record (unless `digest` is `Missing`, which leaves the record out).
    fn release_with(&self, tag: &str, client: &str, digest: Digest) {
        let dir = self.path(&format!("releases/download/{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(ASSET), client).unwrap();
        let sha = match digest {
            Digest::Right => hex(&Sha256::digest(client.as_bytes())),
            Digest::Wrong => "ab".repeat(32),
            Digest::Missing => return,
        };
        std::fs::write(
            self.path(&format!("api/releases/tags/{tag}")),
            record(tag, &[("neno.debug", &"cd".repeat(32)), (ASSET, &sha)]),
        )
        .unwrap();
    }

    /// A release `tag` with no Client, as releases before 0.0.2 are.
    fn release_without_client(&self, tag: &str) {
        std::fs::create_dir_all(self.path(&format!("releases/download/{tag}"))).unwrap();
        std::fs::write(
            self.path(&format!("api/releases/tags/{tag}")),
            record(tag, &[("neno", &"cd".repeat(32))]),
        )
        .unwrap();
    }

    /// Makes `tag` the latest release, for the API and its download link.
    fn latest(&self, tag: &str) {
        let record = self.path(&format!("api/releases/tags/{tag}"));
        if record.exists() {
            std::fs::copy(&record, self.path("api/releases/latest")).unwrap();
        }
        let from = self.path(&format!("releases/download/{tag}/{ASSET}"));
        if from.exists() {
            let to = self.path("releases/latest/download");
            std::fs::create_dir_all(&to).unwrap();
            std::fs::copy(from, to.join(ASSET)).unwrap();
        }
    }

    /// Runs the script with a clean environment plus `env`. The install
    /// directory isn't on PATH unless `env` sets PATH.
    fn run(&self, env: &[(&str, &str)]) -> Output {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../install.sh");
        let mut command = Command::new(shell());
        command
            .arg(script)
            .env_clear()
            .env("HOME", self.path("home"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("NENO_RELEASES_URL", url(&self.path("releases")))
            .env("NENO_API_URL", url(&self.path("api")));
        for (name, value) in env {
            command.env(name, value);
        }
        command.output().unwrap()
    }
}

/// `dash` where it is installed, else `sh`.
fn shell() -> &'static str {
    let dash = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|dir| dir.join("dash").is_file());
    if dash { "dash" } else { "sh" }
}

fn url(path: &Path) -> String {
    format!("file://{}", path.display())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A GitHub release record as its API gives it, with the fields the
/// script must skip: the uploader's own `name` and `url`, and notes with
/// commas and brackets.
fn record(tag: &str, assets: &[(&str, &str)]) -> String {
    let assets: Vec<String> = assets
        .iter()
        .enumerate()
        .map(|(id, (name, sha))| {
            format!(
                r#"{{"url": "https://api.github.com/repos/o/neno/releases/assets/{id}", "id": {id},
                "name": "{name}", "label": "",
                "uploader": {{"login": "someone", "name": "Some One", "url": "https://api.github.com/users/someone"}},
                "size": 1, "digest": "sha256:{sha}",
                "browser_download_url": "https://github.com/o/neno/releases/download/{tag}/{name}"}}"#
            )
        })
        .collect();
    format!(
        r#"{{"url": "https://api.github.com/repos/o/neno/releases/1", "tag_name": "{tag}",
        "name": "neno {tag}", "body": "Notes, with {{braces}} and [brackets], \"quotes\".",
        "assets": [{}]}}"#,
        assets.join(", ")
    )
}

fn executable(path: &Path, script: &str) {
    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The names in `dir`, hidden ones (the script's temporary file) included.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn installs_the_latest_release_into_the_users_bin_directory() {
    let fake = Fake::new();
    fake.release("v0.0.2", Digest::Right);
    let client = fake.release("v0.0.3", Digest::Right);
    fake.latest("v0.0.3");

    let output = fake.run(&[]);

    assert!(output.status.success(), "{}", stderr(&output));
    let installed = fake.bin_dir().join("neno");
    assert_eq!(std::fs::read_to_string(&installed).unwrap(), client);
    let mode = std::fs::metadata(&installed).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    assert_eq!(names(&fake.bin_dir()), ["neno"]);
    let messages = stderr(&output);
    assert!(messages.contains("v0.0.3"), "{messages}");
    assert!(messages.contains("export PATH="), "not on PATH: {messages}");
    assert!(!messages.contains("keeps its version"), "{messages}");
    assert!(
        messages
            .lines()
            .all(|line| line.starts_with("neno install: ")),
        "{messages}"
    );
}

#[test]
fn installs_the_version_named_with_or_without_a_v() {
    for version in ["0.0.2", "v0.0.2"] {
        let fake = Fake::new();
        let client = fake.release("v0.0.2", Digest::Right);
        fake.release("v0.0.3", Digest::Right);
        fake.latest("v0.0.3");

        let output = fake.run(&[("NENO_VERSION", version)]);

        assert!(output.status.success(), "{version}: {}", stderr(&output));
        let installed = std::fs::read_to_string(fake.bin_dir().join("neno")).unwrap();
        assert_eq!(installed, client, "{version}");
    }
}

#[test]
fn installs_into_the_directory_named() {
    let fake = Fake::new();
    fake.release("v0.0.2", Digest::Right);
    fake.latest("v0.0.2");
    let dir = fake.path("tools/bin");

    let output = fake.run(&[("NENO_INSTALL_DIR", dir.to_str().unwrap())]);

    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(names(&dir), ["neno"]);
    assert!(!fake.bin_dir().exists());
}

#[test]
fn a_download_whose_sha256_differs_installs_nothing() {
    let fake = Fake::new();
    fake.release("v0.0.2", Digest::Wrong);
    fake.latest("v0.0.2");

    let output = fake.run(&[]);

    assert!(!output.status.success());
    let messages = stderr(&output);
    let client = std::fs::read(fake.path(&format!("releases/download/v0.0.2/{ASSET}"))).unwrap();
    assert!(
        messages.contains(&hex(&Sha256::digest(&client))),
        "{messages}"
    );
    assert!(messages.contains(&"ab".repeat(32)), "{messages}");
    assert!(
        names(&fake.bin_dir()).is_empty(),
        "{:?}",
        names(&fake.bin_dir())
    );
}

#[test]
fn without_a_sha256_the_latest_release_installs_with_a_note() {
    let fake = Fake::new();
    let client = fake.release("v0.0.2", Digest::Missing);
    fake.latest("v0.0.2");

    let output = fake.run(&[]);

    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        std::fs::read_to_string(fake.bin_dir().join("neno")).unwrap(),
        client
    );
    assert!(
        stderr(&output).contains("only HTTPS"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn another_machine_stops_before_any_download() {
    let cases = [
        (("FAKE_ARCH", "aarch64"), "x86_64"),
        (("FAKE_OS", "Darwin"), "Linux"),
        (("FAKE_LIBC", "glibc 2.28"), "2.34"),
        (("FAKE_LIBC", ""), "glibc"),
    ];
    for ((name, value), says) in cases {
        let fake = Fake::new();
        fake.release("v0.0.2", Digest::Right);
        fake.latest("v0.0.2");

        let output = fake.run(&[(name, value)]);

        assert!(!output.status.success(), "{name}={value}");
        let messages = stderr(&output);
        assert!(messages.contains(says), "{name}={value}: {messages}");
        if !value.is_empty() {
            assert!(messages.contains(value), "{name}={value}: {messages}");
        }
        assert!(!fake.bin_dir().exists(), "{name}={value}");
    }
    let fake = Fake::new();
    let output = fake.run(&[("FAKE_LIBC", "glibc 2.28")]);
    let messages = stderr(&output);
    for distribution in ["AlmaLinux 9", "Ubuntu 22.04", "Debian 12"] {
        assert!(messages.contains(distribution), "{messages}");
    }
}

#[test]
fn a_download_that_doesnt_run_leaves_the_installed_neno_alone() {
    let fake = Fake::new();
    fake.release_with("v0.0.2", "#!/bin/sh\nexit 3\n", Digest::Right);
    fake.latest("v0.0.2");
    std::fs::create_dir_all(fake.bin_dir()).unwrap();
    executable(&fake.bin_dir().join("neno"), "old neno\n");

    let output = fake.run(&[]);

    assert!(!output.status.success());
    let messages = stderr(&output);
    assert!(messages.contains("doesn't run"), "{messages}");
    assert!(messages.contains("NENO_INSTALL_DIR"), "{messages}");
    assert_eq!(
        std::fs::read_to_string(fake.bin_dir().join("neno")).unwrap(),
        "old neno\n"
    );
    assert_eq!(names(&fake.bin_dir()), ["neno"]);
}

#[test]
fn a_release_without_the_client_points_to_the_releases_page() {
    let fake = Fake::new();
    fake.release_without_client("v0.0.1");
    fake.latest("v0.0.1");

    for env in [&[][..], &[("NENO_VERSION", "0.0.1")]] {
        let output = fake.run(env);

        assert!(!output.status.success(), "{env:?}");
        let messages = stderr(&output);
        assert!(messages.contains("before 0.0.2"), "{env:?}: {messages}");
        assert!(messages.contains(ASSET), "{env:?}: {messages}");
        assert!(
            messages.contains(&url(&fake.path("releases"))),
            "{env:?}: {messages}"
        );
        assert!(names(&fake.bin_dir()).is_empty(), "{env:?}");
    }
}

#[test]
fn replacing_an_installed_neno_says_a_running_one_keeps_its_version() {
    let fake = Fake::new();
    let client = fake.release("v0.0.3", Digest::Right);
    fake.latest("v0.0.3");
    std::fs::create_dir_all(fake.bin_dir()).unwrap();
    executable(
        &fake.bin_dir().join("neno"),
        "#!/bin/sh\necho 'neno 0.0.2'\n",
    );

    let output = fake.run(&[]);

    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        std::fs::read_to_string(fake.bin_dir().join("neno")).unwrap(),
        client
    );
    assert!(
        stderr(&output).contains("Ctrl+Shift+Q"),
        "{}",
        stderr(&output)
    );
    assert_eq!(names(&fake.bin_dir()), ["neno"]);
}

#[test]
fn says_when_another_neno_comes_first_on_path() {
    let fake = Fake::new();
    fake.release("v0.0.2", Digest::Right);
    fake.latest("v0.0.2");
    let other = fake.path("other");
    std::fs::create_dir_all(&other).unwrap();
    executable(&other.join("neno"), "#!/bin/sh\necho 'neno 0.0.1'\n");
    let path = format!(
        "{}:{}:{}:/usr/bin:/bin",
        fake.path("bin").display(),
        other.display(),
        fake.bin_dir().display()
    );

    let output = fake.run(&[("PATH", &path)]);

    assert!(output.status.success(), "{}", stderr(&output));
    let messages = stderr(&output);
    assert!(
        messages.contains(&other.join("neno").display().to_string()),
        "{messages}"
    );
    assert!(!messages.contains("export PATH="), "on PATH: {messages}");
}

#[test]
fn says_which_neno_runs_when_the_install_directory_isnt_on_path() {
    let fake = Fake::new();
    fake.release("v0.0.2", Digest::Right);
    fake.latest("v0.0.2");
    let other = fake.path("other");
    std::fs::create_dir_all(&other).unwrap();
    executable(&other.join("neno"), "#!/bin/sh\necho 'neno 0.0.1'\n");
    let path = format!(
        "{}:{}:/usr/bin:/bin",
        fake.path("bin").display(),
        other.display()
    );

    let output = fake.run(&[("PATH", &path)]);

    assert!(output.status.success(), "{}", stderr(&output));
    let messages = stderr(&output);
    assert!(messages.contains("export PATH="), "{messages}");
    assert!(
        messages.contains(&other.join("neno").display().to_string()),
        "{messages}"
    );
}

#[test]
fn an_install_directory_on_path_with_a_trailing_slash_is_on_path() {
    let fake = Fake::new();
    fake.release("v0.0.2", Digest::Right);
    fake.latest("v0.0.2");
    let path = format!(
        "{}:{}/:/usr/bin:/bin",
        fake.path("bin").display(),
        fake.bin_dir().display()
    );

    let output = fake.run(&[("PATH", &path)]);

    assert!(output.status.success(), "{}", stderr(&output));
    let messages = stderr(&output);
    assert!(!messages.contains("export PATH="), "{messages}");
    assert!(!messages.contains("comes first"), "{messages}");
}
