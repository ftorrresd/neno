//! neno's own host-key checking (ADR 0008), through `KnownHosts`: the
//! user's OpenSSH known_hosts files are read, neno's own file is read and is
//! the only one written.
//!
//! The keys and hashed entries below come from `ssh-keygen` (OpenSSH 9.9).

use std::fs;
use std::path::{Path, PathBuf};

use neno_client_core::ssh::{HostKeyCheck, KnownHosts, KnownHostsFiles, PublicKey};

const KEY_A: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJn3wXMcABnrhoYBxj4i/NwRGy/PR9YtOJHDMa2eKt9p";
const KEY_A_FINGERPRINT: &str = "SHA256:YOa+wQRjREMrW7WGZJFTvY9F2D5E7abap1GutjV9GpI";
const KEY_B: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINB637VsaNf5ZEG70x/wMKUxaSrW/0WYMthwrbtb4KVL";
const ECDSA_KEY: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBOfcZ/vaTSkDMyDk/7kxFyRHSxJIT9Qy2UTiBRDBXKi2sNIB59xlF+pxnSI3Xkfkh+ZfX2L0Mo69ppa1Mh5wgdo=";

/// `ssh-keygen -H` of `127.0.0.1 <KEY_A>`.
const HASHED_PORT_22: &str = "|1|dZNxMF/3mGmCVFmXH5iEak2j1D8=|fHf/VymWssvMZVQzHd3vvfiBZgA=";
/// `ssh-keygen -H` of `[127.0.0.1]:2222 <KEY_A>`.
const HASHED_PORT_2222: &str = "|1|SZI144TH0Xe7eBc7JDnR75lQJ8U=|PUluO2BM4fkTcx0hkmox9ha/JIs=";

fn key(openssh: &str) -> PublicKey {
    PublicKey::from_openssh(openssh).expect("a valid public key")
}

/// A temporary directory holding one OpenSSH known_hosts file and neno's
/// own file (which doesn't exist until neno writes it).
struct Files {
    dir: tempfile::TempDir,
}

impl Files {
    fn new(openssh: &str) -> Files {
        let dir = tempfile::tempdir().expect("temporary directory");
        fs::write(dir.path().join("ssh_known_hosts"), openssh).expect("write known_hosts");
        Files { dir }
    }

    fn openssh(&self) -> PathBuf {
        self.dir.path().join("ssh_known_hosts")
    }

    fn neno(&self) -> PathBuf {
        self.dir.path().join("neno/known_hosts")
    }

    fn with_neno(self, text: &str) -> Files {
        fs::create_dir_all(self.neno().parent().unwrap()).unwrap();
        fs::write(self.neno(), text).unwrap();
        self
    }

    fn known_hosts(&self) -> KnownHosts {
        KnownHosts::new(KnownHostsFiles {
            openssh: vec![self.openssh()],
            neno: self.neno(),
        })
    }

    fn check(&self, host: &str, port: u16, presented: &str) -> HostKeyCheck {
        self.known_hosts().check(host, port, &key(presented))
    }
}

fn assert_known(check: HostKeyCheck) {
    assert!(matches!(check, HostKeyCheck::Known), "{check:?}");
}

fn assert_new(check: HostKeyCheck) {
    assert!(matches!(check, HostKeyCheck::New(_)), "{check:?}");
}

#[test]
fn a_key_listed_for_the_host_is_known() {
    let files = Files::new(&format!("127.0.0.1 {KEY_A}\n"));
    assert_known(files.check("127.0.0.1", 22, KEY_A));
}

#[test]
fn an_unlisted_host_is_new_and_shows_its_fingerprint() {
    let files = Files::new(&format!("other.example {KEY_A}\n"));
    match files.check("dev.example", 22, KEY_A) {
        HostKeyCheck::New(new) => {
            assert_eq!(new.fingerprint(), KEY_A_FINGERPRINT);
            assert_eq!(new.algorithm(), "ssh-ed25519");
            assert_eq!(new.host, "dev.example");
            assert_eq!(new.port, 22);
        }
        other => panic!("expected a new host key, got {other:?}"),
    }
}

#[test]
fn missing_files_mean_every_key_is_new() {
    let dir = tempfile::tempdir().unwrap();
    let known_hosts = KnownHosts::new(KnownHostsFiles {
        openssh: vec![dir.path().join("absent")],
        neno: dir.path().join("also-absent"),
    });
    assert_new(known_hosts.check("dev.example", 22, &key(KEY_A)));
}

#[test]
fn fields_may_be_separated_by_tabs_and_comments_and_bad_lines_are_skipped() {
    let files = Files::new(&format!(
        "# a comment\n\nthis line is not an entry\n  dev.example\t{}\t{}  a comment\n",
        KEY_A.split(' ').next().unwrap(),
        KEY_A.split(' ').nth(1).unwrap(),
    ));
    assert_known(files.check("dev.example", 22, KEY_A));
}

#[test]
fn wildcard_patterns_match_host_names() {
    let files = Files::new(&format!(
        "*.example.com {KEY_A}\nweb?.example.org {KEY_A}\n[*.example.net]:2222 {KEY_A}\n"
    ));
    assert_known(files.check("dev.example.com", 22, KEY_A));
    assert_known(files.check("web1.example.org", 22, KEY_A));
    assert_new(files.check("web12.example.org", 22, KEY_A));
    assert_known(files.check("db.example.net", 2222, KEY_A));
    assert_new(files.check("db.example.net", 22, KEY_A));
}

#[test]
fn a_negated_pattern_excludes_a_host() {
    let files = Files::new(&format!("*.example.com,!secret.example.com {KEY_A}\n"));
    assert_known(files.check("dev.example.com", 22, KEY_A));
    assert_new(files.check("secret.example.com", 22, KEY_A));
}

#[test]
fn host_names_match_without_regard_to_case() {
    let files = Files::new(&format!("Dev.Example.COM {KEY_A}\n"));
    assert_known(files.check("dev.example.com", 22, KEY_A));
    assert_known(files.check("DEV.example.com", 22, KEY_A));
}

#[test]
fn a_non_standard_port_is_matched_in_brackets() {
    let files = Files::new(&format!("127.0.0.1 {KEY_A}\n[127.0.0.1]:2222 {KEY_B}\n"));
    assert_known(files.check("127.0.0.1", 22, KEY_A));
    assert_known(files.check("127.0.0.1", 2222, KEY_B));
    assert_new(files.check("127.0.0.1", 2200, KEY_A));
}

#[test]
fn hashed_host_names_match() {
    let files = Files::new(&format!(
        "{HASHED_PORT_22} {KEY_A}\n{HASHED_PORT_2222} {KEY_A}\n"
    ));
    assert_known(files.check("127.0.0.1", 22, KEY_A));
    assert_known(files.check("127.0.0.1", 2222, KEY_A));
    assert_new(files.check("127.0.0.2", 22, KEY_A));
}

#[test]
fn a_revoked_key_is_refused_even_when_it_is_also_listed() {
    let files = Files::new(&format!("dev.example {KEY_A}\n@revoked * {KEY_A}\n"));
    match files.check("dev.example", 22, KEY_A) {
        HostKeyCheck::Revoked(revoked) => {
            assert_eq!(revoked.fingerprint(), KEY_A_FINGERPRINT);
            assert_eq!(revoked.line.path, files.openssh());
            assert_eq!(revoked.line.line, 2);
        }
        other => panic!("expected a revoked host key, got {other:?}"),
    }
}

#[test]
fn a_revoked_line_in_nenos_own_file_is_honoured() {
    let files = Files::new(&format!("dev.example {KEY_A}\n"))
        .with_neno(&format!("@revoked\tdev.example\t{KEY_A}\n"));
    assert!(matches!(
        files.check("dev.example", 22, KEY_A),
        HostKeyCheck::Revoked(_)
    ));
}

#[test]
fn trusting_a_revoked_key_does_not_make_it_known() {
    let files = Files::new(&format!("@revoked * {KEY_A}\n"));
    files
        .known_hosts()
        .trust("dev.example", 22, &key(KEY_A))
        .expect("trust");
    assert!(matches!(
        files.check("dev.example", 22, KEY_A),
        HostKeyCheck::Revoked(_)
    ));
}

#[test]
fn cert_authority_lines_do_not_make_a_key_known() {
    let files = Files::new(&format!("@cert-authority dev.example {KEY_A}\n"));
    assert_new(files.check("dev.example", 22, KEY_A));
}

#[test]
fn a_different_key_of_the_same_type_has_changed() {
    let files = Files::new(&format!("dev.example {KEY_B}\n"));
    match files.check("dev.example", 22, KEY_A) {
        HostKeyCheck::Changed(changed) => {
            assert_eq!(changed.fingerprint(), KEY_A_FINGERPRINT);
            assert_eq!(changed.outdated.len(), 1);
            assert_eq!(changed.outdated[0].path, files.openssh());
            assert_eq!(changed.outdated[0].line, 1);
            let advice = changed
                .ssh_keygen_advice()
                .expect("advice for the OpenSSH file");
            assert!(advice.contains("ssh-keygen -R dev.example"), "{advice}");
        }
        other => panic!("expected a changed host key, got {other:?}"),
    }
}

#[test]
fn the_ssh_keygen_advice_names_a_non_standard_port_in_brackets() {
    let files = Files::new(&format!("[dev.example]:2222 {KEY_B}\n"));
    let HostKeyCheck::Changed(changed) = files.check("dev.example", 2222, KEY_A) else {
        panic!("expected a changed host key");
    };
    let advice = changed.ssh_keygen_advice().unwrap();
    assert!(
        advice.contains("ssh-keygen -R '[dev.example]:2222'"),
        "{advice}"
    );
}

#[test]
fn a_changed_key_in_nenos_own_file_needs_no_ssh_keygen() {
    let files = Files::new("").with_neno(&format!("dev.example {KEY_B}\n"));
    let HostKeyCheck::Changed(changed) = files.check("dev.example", 22, KEY_A) else {
        panic!("expected a changed host key");
    };
    assert_eq!(changed.outdated[0].path, files.neno());
    assert_eq!(changed.ssh_keygen_advice(), None);
}

#[test]
fn a_key_of_another_type_is_new_and_lists_the_known_types() {
    let files = Files::new(&format!("dev.example {ECDSA_KEY}\n"));
    match files.check("dev.example", 22, KEY_A) {
        HostKeyCheck::New(new) => {
            assert_eq!(new.other_known_algorithms, vec!["ecdsa-sha2-nistp256"]);
        }
        other => panic!("expected a new host key, got {other:?}"),
    }
}

#[test]
fn trusting_a_key_writes_only_nenos_own_file() {
    let files = Files::new(&format!("other.example {KEY_B}\n"));
    let before = fs::read(files.openssh()).unwrap();

    files
        .known_hosts()
        .trust("dev.example", 2222, &key(KEY_A))
        .expect("trust");

    assert_eq!(fs::read(files.openssh()).unwrap(), before);
    assert_known(files.check("dev.example", 2222, KEY_A));
    let neno = fs::read_to_string(files.neno()).unwrap();
    assert_eq!(neno, format!("[dev.example]:2222 {KEY_A}\n"));
    assert_eq!(mode(&files.neno()), 0o600);
    assert_eq!(mode(files.neno().parent().unwrap()), 0o700);
}

#[test]
fn trusting_a_changed_key_replaces_the_outdated_key_in_nenos_own_file() {
    let files = Files::new("").with_neno(&format!(
        "dev.example {KEY_B}\ndev.example {ECDSA_KEY}\nother.example {KEY_B}\n"
    ));
    files
        .known_hosts()
        .trust("dev.example", 22, &key(KEY_A))
        .expect("trust");

    assert_known(files.check("dev.example", 22, KEY_A));
    assert_known(files.check("dev.example", 22, ECDSA_KEY));
    assert_known(files.check("other.example", 22, KEY_B));
    assert!(matches!(
        files.check("dev.example", 22, KEY_B),
        HostKeyCheck::Changed(_)
    ));
}

#[test]
fn trusting_a_key_that_changed_in_the_openssh_file_leaves_that_file_alone() {
    let files = Files::new(&format!("dev.example {KEY_B}\n"));
    let before = fs::read(files.openssh()).unwrap();
    files
        .known_hosts()
        .trust("dev.example", 22, &key(KEY_A))
        .expect("trust");

    assert_known(files.check("dev.example", 22, KEY_A));
    assert_eq!(fs::read(files.openssh()).unwrap(), before);
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}
