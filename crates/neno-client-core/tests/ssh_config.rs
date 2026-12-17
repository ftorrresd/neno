//! ssh_config support: any alias in `~/.ssh/config` works as a Host and
//! resolves to what `ssh` would connect to.
//!
//! Resolution tests need no container. Expected values come from
//! ssh_config(5) and, where `ssh` is installed, from `ssh -G` itself.
//!
//! The tests named `..._on_<distro>` connect to container Hosts (Seam 1) and
//! run only with `NENO_CONTAINER_TESTS=1` (`cargo xtask ci hosts`). They
//! need `ssh-keygen`, `ssh-agent` and `ssh-add`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::time::Instant;

use neno_client_core::Secret;
use neno_client_core::ssh::{
    AgentSocket, AuthMethod, BoxFuture, Destination, HostKeyDecision, LocalAccount, NewHostKey,
    PassphraseRequest, Prompter, SshConfig, SshConfigError, SshConnection, SshError, connect,
};
use neno_test_hosts::{Distro, Host, TEST_USER};

/// A home directory with a `.ssh/config` in it, and neno's own known_hosts
/// file next to it.
struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn with_config(config: &str) -> Home {
        let dir = tempfile::tempdir().expect("temporary directory");
        std::fs::create_dir_all(dir.path().join("home/.ssh")).unwrap();
        let home = Home { dir };
        home.write(".ssh/config", config);
        home
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    fn ssh_config(&self) -> SshConfig {
        SshConfig {
            path: self.path().join(".ssh/config"),
            local: LocalAccount {
                user: "alice".to_owned(),
                home: self.path(),
                uid: 1000,
                host_name: "desk.example.org".to_owned(),
            },
            neno_known_hosts: self.dir.path().join("neno/known_hosts"),
        }
    }
}

fn resolve(home: &Home, host: &str) -> neno_client_core::ssh::ResolvedHost {
    home.ssh_config()
        .resolve(&Destination::new(host))
        .unwrap_or_else(|e| panic!("resolve {host}: {e}"))
}

#[test]
fn an_alias_resolves_to_its_host_name_user_and_port() {
    let home = Home::with_config("Host dev\n    HostName 10.0.0.5\n    User bob\n    Port 2222\n");
    let target = resolve(&home, "dev").target;
    assert_eq!(target.host, "10.0.0.5");
    assert_eq!(target.user, "bob");
    assert_eq!(target.port, 2222);
}

#[test]
fn a_name_in_no_block_connects_as_the_local_user_on_port_22() {
    let home = Home::with_config("Host dev\n    User bob\n");
    let target = resolve(&home, "db.example.com").target;
    assert_eq!(target.host, "db.example.com");
    assert_eq!(target.user, "alice");
    assert_eq!(target.port, 22);
}

#[test]
fn the_hosts_own_user_and_port_win_and_match_user_sees_them() {
    // Checked with `ssh -G -F <file> [-l root] [-p 22] dev`.
    let home = Home::with_config(
        "Host dev\n    HostName 10.0.0.5\n    User bob\n\
         Match host 10.0.0.5 user root\n    Port 2200\n\
         Host *\n    Port 2222\n",
    );
    let target = resolve(&home, "dev").target;
    assert_eq!((target.user.as_str(), target.port), ("bob", 2222));

    let as_root = Destination {
        host: "dev".to_owned(),
        user: Some("root".to_owned()),
        port: None,
    };
    let target = home.ssh_config().resolve(&as_root).unwrap().target;
    assert_eq!((target.user.as_str(), target.port), ("root", 2200));

    let on_port_22 = Destination {
        port: Some(22),
        ..as_root
    };
    let target = home.ssh_config().resolve(&on_port_22).unwrap().target;
    assert_eq!((target.host.as_str(), target.port), ("10.0.0.5", 22));
}

#[test]
fn host_name_expands_percent_h_and_is_lower_cased() {
    // `ssh -G` prints `hostname web.internal.example.com` for `Web`, and
    // `hostname bare` for `BARE`: `Host` patterns are case-sensitive, the
    // resolved name is lower-cased.
    let home = Home::with_config("Host Web\n    HostName %h.Internal.example.com\n");
    assert_eq!(
        resolve(&home, "Web").target.host,
        "web.internal.example.com"
    );
    assert_eq!(resolve(&home, "BARE").target.host, "bare");
}

#[test]
fn included_files_and_match_blocks_apply() {
    let home = Home::with_config(
        "Include conf.d/*.conf\n\
         Match originalhost web* localuser alice\n    User deploy\n\
         Match host 192.168.7.* !localuser root\n    Port 2201\n\
         Match localuser nobody\n    Port 9999\n",
    );
    home.write(
        ".ssh/conf.d/10-lab.conf",
        "Host web1 web2\n    HostName 192.168.7.%h\n",
    );
    home.write(
        ".ssh/conf.d/20-other.conf",
        "Host db\n    HostName 10.1.1.1\n",
    );
    home.write(".ssh/conf.d/README", "Host web1\n    Port 1\n");

    let web = resolve(&home, "web2").target;
    assert_eq!(
        (web.host.as_str(), web.user.as_str(), web.port),
        ("192.168.7.web2", "deploy", 2201)
    );
    let db = resolve(&home, "db").target;
    assert_eq!(
        (db.host.as_str(), db.user.as_str(), db.port),
        ("10.1.1.1", "alice", 22)
    );
}

#[test]
fn every_resolve_reads_the_file_afresh() {
    let home = Home::with_config("Host dev\n    HostName 10.0.0.5\n");
    let config = home.ssh_config();
    assert_eq!(
        config
            .resolve(&Destination::new("dev"))
            .unwrap()
            .target
            .host,
        "10.0.0.5"
    );

    home.write(
        ".ssh/config",
        "Include more\nHost dev\n    HostName 10.0.0.5\n",
    );
    home.write(".ssh/more", "Host dev\n    HostName 10.0.0.6\n");
    assert_eq!(
        config
            .resolve(&Destination::new("dev"))
            .unwrap()
            .target
            .host,
        "10.0.0.6"
    );

    std::fs::remove_file(home.path().join(".ssh/config")).unwrap();
    assert_eq!(
        config
            .resolve(&Destination::new("dev"))
            .unwrap()
            .target
            .host,
        "dev"
    );
}

#[test]
fn without_identity_file_the_agent_and_the_default_keys_that_exist_are_used() {
    let home = Home::with_config("");
    home.write(".ssh/id_ed25519", "");
    home.write(".ssh/id_rsa", "");
    let keys = [
        home.path().join(".ssh/id_rsa"),
        home.path().join(".ssh/id_ed25519"),
    ];
    assert_eq!(
        resolve(&home, "dev").target.auth,
        vec![
            AuthMethod::AgentKeys {
                socket: AgentSocket::Env,
                key_files: keys.to_vec(),
            },
            AuthMethod::Agent(AgentSocket::Env),
            AuthMethod::KeyFile(keys[0].clone()),
            AuthMethod::KeyFile(keys[1].clone()),
            AuthMethod::KeyboardInteractive,
            AuthMethod::Password,
        ]
    );

    let empty = Home::with_config("");
    assert_eq!(
        resolve(&empty, "dev").target.auth,
        vec![
            AuthMethod::Agent(AgentSocket::Env),
            AuthMethod::KeyboardInteractive,
            AuthMethod::Password,
        ]
    );
}

#[test]
fn identity_files_accumulate_in_order_with_tokens_expanded() {
    let home = Home::with_config(
        "Host dev\n    HostName Dev.Example.com\n    User bob\n    Port 2222\n\
         \x20   IdentityFile ~/.ssh/id_work\n\
         Host *\n    IdentityFile %d/keys/%h_%r_%p_%n_%u_%i_%L_%l_%%\n",
    );
    let home_dir = home.path();
    let files = vec![
        home_dir.join(".ssh/id_work"),
        home_dir.join("keys/dev.example.com_bob_2222_dev_alice_1000_desk_desk.example.org_%"),
    ];
    assert_eq!(
        resolve(&home, "dev").target.auth,
        vec![
            AuthMethod::AgentKeys {
                socket: AgentSocket::Env,
                key_files: files.clone(),
            },
            AuthMethod::Agent(AgentSocket::Env),
            AuthMethod::KeyFile(files[0].clone()),
            AuthMethod::KeyFile(files[1].clone()),
            AuthMethod::KeyboardInteractive,
            AuthMethod::Password,
        ],
        "configured files are used even if they don't exist"
    );
}

#[test]
fn identities_only_leaves_out_the_agents_other_keys() {
    let home = Home::with_config(
        "Host dev\n    IdentitiesOnly yes\n    IdentityFile ~/.ssh/id_work.pub\n\
         \x20   IdentityAgent ~/.agent/%r.sock\n",
    );
    let file = home.path().join(".ssh/id_work.pub");
    assert_eq!(
        resolve(&home, "dev").target.auth,
        vec![
            AuthMethod::AgentKeys {
                socket: AgentSocket::Path(home.path().join(".agent/alice.sock")),
                key_files: vec![file.clone()],
            },
            AuthMethod::KeyFile(file),
            AuthMethod::KeyboardInteractive,
            AuthMethod::Password,
        ]
    );
}

#[test]
fn identity_agent_none_variables_and_pubkey_authentication_no() {
    let file = |home: &Home| home.path().join(".ssh/k");
    let no_agent = Home::with_config("IdentityAgent none\nIdentityFile ~/.ssh/k\n");
    assert_eq!(
        resolve(&no_agent, "dev").target.auth[0],
        AuthMethod::KeyFile(file(&no_agent))
    );

    let variable = Home::with_config("IdentityAgent $HOME\nIdentityFile ~/.ssh/k\n");
    let socket = AgentSocket::Path(PathBuf::from(std::env::var_os("HOME").unwrap()));
    assert_eq!(
        resolve(&variable, "dev").target.auth[1],
        AuthMethod::Agent(socket)
    );

    let unset = Home::with_config(
        "IdentityAgent $NENO_TEST_SURELY_UNSET_VARIABLE\nIdentityFile ~/.ssh/k\n",
    );
    assert_eq!(
        resolve(&unset, "dev").target.auth[0],
        AuthMethod::KeyFile(file(&unset))
    );

    let default = Home::with_config("IdentityAgent SSH_AUTH_SOCK\nIdentityFile ~/.ssh/k\n");
    assert_eq!(
        resolve(&default, "dev").target.auth[1],
        AuthMethod::Agent(AgentSocket::Env)
    );

    let no_keys = Home::with_config("PubkeyAuthentication no\nIdentityFile ~/.ssh/k\n");
    assert_eq!(
        resolve(&no_keys, "dev").target.auth,
        vec![AuthMethod::KeyboardInteractive, AuthMethod::Password]
    );
}

/// The publickey methods `ssh` would use for `IdentityFile ~/.ssh/k`,
/// with the agent from `SSH_AUTH_SOCK`.
fn key_methods(home: &Home) -> Vec<AuthMethod> {
    let key = home.path().join(".ssh/k");
    vec![
        AuthMethod::AgentKeys {
            socket: AgentSocket::Env,
            key_files: vec![key.clone()],
        },
        AuthMethod::Agent(AgentSocket::Env),
        AuthMethod::KeyFile(key),
    ]
}

#[test]
fn keyboard_interactive_and_password_follow_the_keys_unless_turned_off() {
    let home = Home::with_config(
        "IdentityFile ~/.ssh/k\n\
         Host no-password\n    PasswordAuthentication no\n\
         Host no-prompts\n    ChallengeResponseAuthentication no\n\
         Host password-first\n    PreferredAuthentications password,publickey,gssapi-with-mic\n\
         Host keys-only\n    PreferredAuthentications publickey\n\
         Host once\n    NumberOfPasswordPrompts 1\n",
    );
    let keys = key_methods(&home);
    let with = |extra: &[AuthMethod]| [keys.clone(), extra.to_vec()].concat();
    assert_eq!(
        resolve(&home, "dev").target.auth,
        with(&[AuthMethod::KeyboardInteractive, AuthMethod::Password]),
        "ssh's default order: publickey, keyboard-interactive, password"
    );
    assert_eq!(
        resolve(&home, "no-password").target.auth,
        with(&[AuthMethod::KeyboardInteractive])
    );
    assert_eq!(
        resolve(&home, "no-prompts").target.auth,
        with(&[AuthMethod::Password])
    );
    assert_eq!(
        resolve(&home, "password-first").target.auth,
        [vec![AuthMethod::Password], keys.clone()].concat()
    );
    assert_eq!(resolve(&home, "keys-only").target.auth, keys);
    assert_eq!(resolve(&home, "dev").target.password_attempts, 3);
    assert_eq!(resolve(&home, "once").target.password_attempts, 1);
    for host in ["dev", "no-password", "password-first", "keys-only", "once"] {
        assert!(warned(&home, host).is_empty(), "{host}");
    }
}

/// Runs `ssh-keygen` with `args` in `dir`.
fn ssh_keygen(dir: &Path, args: &[&str]) {
    let output = Command::new("ssh-keygen")
        .arg("-q")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run ssh-keygen");
    assert!(output.status.success(), "ssh-keygen {args:?}: {output:?}");
}

#[test]
fn certificate_files_are_offered_with_the_identity_file_of_their_key() {
    let home = Home::with_config(
        "IdentityFile ~/.ssh/k\nIdentityFile ~/.ssh/other\nIdentityAgent none\n\
         CertificateFile ~/.ssh/certificates/%r.pub\n\
         Host stray\n    CertificateFile ~/.ssh/stray-cert.pub\n",
    );
    let ssh = home.path().join(".ssh");
    std::fs::create_dir_all(ssh.join("certificates")).unwrap();
    ssh_keygen(&ssh, &["-t", "ed25519", "-N", "", "-f", "ca"]);
    ssh_keygen(&ssh, &["-t", "ed25519", "-N", "", "-f", "k"]);
    ssh_keygen(&ssh, &["-t", "ed25519", "-N", "", "-f", "other"]);
    ssh_keygen(&ssh, &["-t", "ed25519", "-N", "", "-f", "stray"]);
    for key in ["other", "stray"] {
        ssh_keygen(
            &ssh,
            &["-s", "ca", "-I", key, "-n", "alice", &format!("{key}.pub")],
        );
    }
    std::fs::rename(
        ssh.join("other-cert.pub"),
        ssh.join("certificates/alice.pub"),
    )
    .unwrap();
    // Without its private key in an IdentityFile, a certificate can't be
    // offered.
    std::fs::remove_file(ssh.join("stray")).unwrap();

    let other = ssh.join("other");
    assert_eq!(
        resolve(&home, "dev").target.auth,
        vec![
            AuthMethod::KeyFile(ssh.join("k")),
            AuthMethod::Certificate {
                certificate: ssh.join("certificates/alice.pub"),
                key: other.clone(),
            },
            AuthMethod::KeyFile(other),
            AuthMethod::KeyboardInteractive,
            AuthMethod::Password,
        ]
    );
    assert!(warned(&home, "dev").is_empty());
    assert_eq!(warned(&home, "stray"), ["CertificateFile"]);
    let warning = resolve(&home, "stray").warnings[0].to_string();
    assert!(warning.contains("stray-cert.pub"), "{warning}");
}

#[test]
fn known_hosts_files_come_from_ssh_config() {
    let home = Home::with_config(
        "Host dev\n    HostName 10.0.0.5\n    Port 2222\n    HostKeyAlias dev-key\n\
         \x20   UserKnownHostsFile ~/kh/%h:%p \"~/kh two/%k\"\n\
         \x20   GlobalKnownHostsFile none\n\
         Host other\n    UserKnownHostsFile none\n",
    );
    let config = home.ssh_config();

    let dev = resolve(&home, "dev").target;
    assert_eq!(dev.host_key_alias.as_deref(), Some("dev-key"));
    assert_eq!(dev.host_key_name(), "dev-key");
    assert_eq!(
        dev.known_hosts.openssh,
        vec![
            home.path().join("kh/10.0.0.5:2222"),
            home.path().join("kh two/dev-key"),
        ]
    );
    assert_eq!(dev.known_hosts.neno, config.neno_known_hosts);

    let other = resolve(&home, "other").target;
    assert_eq!(other.host_key_alias, None);
    assert_eq!(
        other.known_hosts.openssh,
        vec![
            PathBuf::from("/etc/ssh/ssh_known_hosts"),
            PathBuf::from("/etc/ssh/ssh_known_hosts2"),
        ]
    );

    let default = resolve(&home, "db").target;
    assert_eq!(
        default.known_hosts.openssh,
        vec![
            home.path().join(".ssh/known_hosts"),
            home.path().join(".ssh/known_hosts2"),
            PathBuf::from("/etc/ssh/ssh_known_hosts"),
            PathBuf::from("/etc/ssh/ssh_known_hosts2"),
        ]
    );
}

#[test]
fn connect_timeout_and_server_alive_settings_apply() {
    let home = Home::with_config(
        "Host slow\n    ConnectTimeout 40\n    ServerAliveInterval 1m\n    ServerAliveCountMax 5\n",
    );
    let slow = resolve(&home, "slow").target;
    assert_eq!(slow.connect_timeout, Duration::from_secs(40));
    assert_eq!(slow.keepalive_interval, Some(Duration::from_secs(60)));
    assert_eq!(slow.keepalive_max, 5);

    // Unset, neno keeps its own defaults (OpenSSH has no keepalive by
    // default; neno needs one to notice a dropped link).
    let default = resolve(&home, "dev").target;
    assert_eq!(default.connect_timeout, Duration::from_secs(15));
    assert_eq!(default.keepalive_interval, Some(Duration::from_secs(15)));
    assert_eq!(default.keepalive_max, 3);
}

/// The directives named by the warnings for `host`, sorted.
fn warned(home: &Home, host: &str) -> Vec<String> {
    let resolved = resolve(home, host);
    for warning in &resolved.warnings {
        assert!(
            warning.to_string().contains(&warning.directive),
            "{warning} doesn't name {}",
            warning.directive
        );
    }
    let mut directives: Vec<String> = resolved
        .warnings
        .into_iter()
        .map(|warning| warning.directive)
        .collect();
    directives.sort();
    directives
}

#[test]
fn unsupported_directives_that_change_the_connection_are_named_in_warnings() {
    let home = Home::with_config(
        "Host dev\n    HostName 10.0.0.5\n\
         \x20   ProxyJump bastion\n\
         \x20   ControlMaster auto\n    ControlPath ~/.ssh/cm-%C\n    ControlPersist 10m\n\
         \x20   GSSAPIAuthentication yes\n\
         \x20   ForwardAgent yes\n\
         \x20   LocalForward 8080 localhost:80\n\
         \x20   StrictHostKeyChecking accept-new\n\
         \x20   SendEnv LANG\n\
         \x20   RemoteCommand tmux attach\n\
         \x20   Ciphers aes256-ctr\n\
         \x20   SomeFutureOption yes\n\
         Host other\n    ProxyCommand ssh -W %h:%p bastion\n    PKCS11Provider /usr/lib/opensc-pkcs11.so\n",
    );
    assert_eq!(
        warned(&home, "dev"),
        [
            "Ciphers",
            "ControlMaster",
            "ControlPath",
            "ControlPersist",
            "ForwardAgent",
            "GSSAPIAuthentication",
            "LocalForward",
            "ProxyJump",
            "RemoteCommand",
            "SendEnv",
            "SomeFutureOption",
            "StrictHostKeyChecking",
        ]
    );
    assert_eq!(warned(&home, "other"), ["PKCS11Provider", "ProxyCommand"]);
    assert!(warned(&home, "elsewhere").is_empty());
}

#[test]
fn honoured_off_and_harmless_directives_give_no_warning() {
    let home = Home::with_config(
        "IgnoreUnknown UseKeychain,Apple*\n\
         Host dev\n    HostName 10.0.0.5\n    User bob\n    Port 2222\n\
         \x20   IdentityFile ~/.ssh/id_work\n    IdentitiesOnly yes\n    IdentityAgent none\n\
         \x20   UserKnownHostsFile ~/.ssh/kh\n    GlobalKnownHostsFile none\n    HostKeyAlias dev\n\
         \x20   ConnectTimeout 10\n    ServerAliveInterval 30\n    ServerAliveCountMax 3\n\
         \x20   ForwardAgent no\n    ForwardX11 no\n    ProxyJump none\n    ProxyCommand none\n\
         \x20   ControlMaster no\n    ControlPath none\n    GSSAPIAuthentication no\n\
         \x20   StrictHostKeyChecking ask\n    PubkeyAuthentication yes\n\
         \x20   LogLevel ERROR\n    Compression yes\n    VisualHostKey yes\n    AddKeysToAgent yes\n\
         \x20   HashKnownHosts yes\n    UpdateHostKeys yes\n    TCPKeepAlive yes\n    EscapeChar none\n\
         \x20   BatchMode no\n    ConnectionAttempts 2\n    Protocol 2\n\
         \x20   UseKeychain yes\n    AppleMagic on\n",
    );
    assert_eq!(warned(&home, "dev"), Vec::<String>::new());
}

#[test]
fn match_blocks_neno_cannot_evaluate_are_skipped_with_a_warning() {
    let home = Home::with_config(
        "Match host dev exec \"test -f ~/.office\"\n    Port 2200\n\
         Match host other localnetwork 10.0.0.0/8\n    Port 2201\n",
    );
    let dev = resolve(&home, "dev");
    assert_eq!(dev.target.port, 22);
    assert_eq!(warned(&home, "dev"), ["Match exec"]);
    assert!(dev.warnings[0].to_string().contains("test -f ~/.office"));
    assert_eq!(warned(&home, "other"), ["Match localnetwork"]);
    // `Match host` fails first, so `exec` is never considered.
    assert!(warned(&home, "elsewhere").is_empty());
}

fn resolve_error(home: &Home, host: &str) -> SshConfigError {
    home.ssh_config()
        .resolve(&Destination::new(host))
        .expect_err("resolving fails")
}

#[test]
fn refuse_connection_refuses_with_its_message() {
    let home = Home::with_config("Host old\n    RefuseConnection \"old was retired, use new\"\n");
    let error = resolve_error(&home, "old");
    assert!(matches!(error, SshConfigError::Refused { .. }), "{error:?}");
    assert!(
        error.to_string().contains("old was retired, use new"),
        "{error}"
    );
    assert!(home.ssh_config().resolve(&Destination::new("new")).is_ok());
}

#[test]
fn an_invalid_file_is_an_error_that_names_it() {
    let home = Home::with_config("Host dev\n    Port twenty-two\n");
    let error = resolve_error(&home, "dev");
    assert!(matches!(error, SshConfigError::Parse { .. }), "{error:?}");
    let config = home.path().join(".ssh/config");
    assert!(
        error.to_string().contains(&config.display().to_string()),
        "{error}"
    );
}

#[test]
fn aliases_are_the_concrete_names_of_host_lines_included_ones_too() {
    let home = Home::with_config(
        "Include ~/.ssh/config.d/*\n\
         Host dev Web-1 *.corp build?? !prod\n    User bob\n\
         Match host db exec \"true\"\n    User carol\n\
         Host *\n    ServerAliveInterval 30\n\
         Host dev mail\n    Port 2200\n",
    );
    home.write(
        ".ssh/config.d/work",
        "Host work-box\n    HostName 10.0.0.9\n",
    );

    let aliases = home.ssh_config().aliases().unwrap();

    assert_eq!(aliases, ["work-box", "dev", "Web-1", "mail"]);
}

#[test]
fn a_missing_file_has_no_aliases_and_an_invalid_one_is_an_error() {
    let home = Home::with_config("");
    std::fs::remove_file(home.path().join(".ssh/config")).unwrap();
    assert!(home.ssh_config().aliases().unwrap().is_empty());

    home.write(".ssh/config", "Host dev\n    Port twenty-two\n");
    let error = home.ssh_config().aliases().unwrap_err();
    assert!(matches!(error, SshConfigError::Parse { .. }), "{error:?}");
}

#[test]
fn unknown_tokens_and_unset_variables_are_errors() {
    // `ssh` fails the same way ("unknown key %Z", "env var ... has no value").
    for config in [
        "Host dev\n    IdentityFile ~/.ssh/id_%Z\n",
        "Host dev\n    UserKnownHostsFile ${NENO_TEST_SURELY_UNSET_VARIABLE}/kh\n",
        "Host dev\n    HostName %r.example.com\n",
    ] {
        let home = Home::with_config(config);
        let error = resolve_error(&home, "dev");
        assert!(
            matches!(error, SshConfigError::Expand { .. }),
            "{config}: {error:?}"
        );
    }
    let home = Home::with_config("Host dev\n    IdentityFile ${HOME}/k\n");
    let home_variable = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert!(
        resolve(&home, "dev")
            .target
            .auth
            .contains(&AuthMethod::KeyFile(home_variable.join("k")))
    );
}

/// What `ssh -G` prints for the settings neno honours, with `~` expanded.
fn ssh_dash_g(
    config: &Path,
    destination: &Destination,
    home: &Path,
) -> Option<BTreeMap<String, Vec<String>>> {
    let mut command = Command::new("ssh");
    command.arg("-G").arg("-F").arg(config);
    if let Some(user) = &destination.user {
        command.args(["-l", user]);
    }
    if let Some(port) = destination.port {
        command.args(["-p", &port.to_string()]);
    }
    let output = match command.arg(&destination.host).output() {
        Ok(output) => output,
        Err(error) => {
            eprintln!("skipped: no ssh to compare with ({error})");
            return None;
        }
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut settings: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in String::from_utf8(output.stdout).unwrap().lines() {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let value = match value.strip_prefix("~/") {
            Some(rest) => home.join(rest).display().to_string(),
            None => value.to_owned(),
        };
        settings.entry(key.to_owned()).or_default().push(value);
    }
    Some(settings)
}

/// The same settings, from neno's resolution.
fn neno_settings(config: &SshConfig, destination: &Destination) -> BTreeMap<String, Vec<String>> {
    let target = config.resolve(destination).expect("resolve").target;
    let mut identity_files = Vec::new();
    let mut identity_agent = None;
    let mut identities_only = "yes";
    for method in &target.auth {
        match method {
            AuthMethod::KeyFile(path) => identity_files.push(path.display().to_string()),
            AuthMethod::AgentKeys {
                socket: AgentSocket::Path(path),
                ..
            } => identity_agent = Some(path.display().to_string()),
            AuthMethod::Agent(_) => identities_only = "no",
            _ => {}
        }
    }
    let mut settings = BTreeMap::from([
        ("hostname".to_owned(), vec![target.host.clone()]),
        ("user".to_owned(), vec![target.user.clone()]),
        ("port".to_owned(), vec![target.port.to_string()]),
        (
            "identitiesonly".to_owned(),
            vec![identities_only.to_owned()],
        ),
        ("identityfile".to_owned(), identity_files),
        (
            "userknownhostsfile".to_owned(),
            vec![
                target.known_hosts.openssh[..target.known_hosts.openssh.len() - 2]
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(" "),
            ],
        ),
    ]);
    if let Some(alias) = target.host_key_alias {
        settings.insert("hostkeyalias".to_owned(), vec![alias]);
    }
    if let Some(agent) = identity_agent {
        settings.insert("identityagent".to_owned(), vec![agent]);
    }
    settings
}

#[test]
fn resolution_matches_ssh_dash_g() {
    let Some(local) = LocalAccount::current() else {
        panic!("no local account")
    };
    let dir = tempfile::tempdir().unwrap();
    let include = dir.path().join("inc");
    std::fs::create_dir(&include).unwrap();
    // `ssh -G` resolves relative Includes and `~` against the real home, so
    // the fixture uses absolute Includes and neno the real local account.
    std::fs::write(
        include.join("lab.conf"),
        "Host web.lab\n    HostName 10.9.0.7\n    Port 2200\n\
         Host db1\n    HostName DB1.Example.ORG\n    User dbuser\n    HostKeyAlias db-key\n\
         \x20   IdentitiesOnly yes\n    IdentityAgent ~/.agent-%r-%h.sock\n",
    )
    .unwrap();
    let config = dir.path().join("config");
    std::fs::write(
        &config,
        format!(
            "Include {}/*.conf\n\
             Host *.lab\n    User labuser\n\
             Match host 10.9.*.* user admin\n    Port 2202\n    IdentityFile ~/.ssh/id_neno_admin\n\
             Match originalhost db*\n    UserKnownHostsFile ~/.ssh/kh_%h_%p_%r_%u_%k {}/kh_%n\n\
             Host *\n    IdentityFile ~/.ssh/id_neno_oracle\n    UserKnownHostsFile ~/.ssh/kh_all\n",
            include.display(),
            dir.path().display()
        ),
    )
    .unwrap();
    let ssh_config = SshConfig {
        path: config.clone(),
        local: local.clone(),
        neno_known_hosts: dir.path().join("neno_known_hosts"),
    };

    for destination in [
        Destination::new("web.lab"),
        Destination {
            user: Some("admin".to_owned()),
            ..Destination::new("web.lab")
        },
        Destination {
            port: Some(2300),
            ..Destination::new("db1")
        },
        Destination::new("Other.Example"),
    ] {
        let Some(expected) = ssh_dash_g(&config, &destination, &local.home) else {
            return;
        };
        let neno = neno_settings(&ssh_config, &destination);
        for (key, value) in &neno {
            assert_eq!(Some(value), expected.get(key), "{key} for {destination:?}");
        }
    }
}

// ---- Against container Hosts ----

/// Starts a Host, or returns `None` when container tests are off.
fn start(distro: Distro) -> Option<Host> {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return None;
    }
    Some(Host::start(distro).expect("start the Host"))
}

/// Trusts new host keys, gives no passphrases, and records what it was
/// asked.
#[derive(Default)]
struct Answers {
    host_keys_asked: Mutex<Vec<NewHostKey>>,
    passphrases_asked: Mutex<Vec<PassphraseRequest>>,
}

impl Answers {
    fn host_keys_asked(&self) -> usize {
        self.host_keys_asked.lock().unwrap().len()
    }

    fn passphrases_asked(&self) -> Vec<PassphraseRequest> {
        self.passphrases_asked.lock().unwrap().clone()
    }
}

impl Prompter for Answers {
    fn confirm_new_host_key<'a>(&'a self, key: &'a NewHostKey) -> BoxFuture<'a, HostKeyDecision> {
        self.host_keys_asked.lock().unwrap().push(key.clone());
        Box::pin(async { HostKeyDecision::Trust })
    }

    fn key_passphrase<'a>(
        &'a self,
        request: &'a PassphraseRequest,
    ) -> BoxFuture<'a, Option<Secret>> {
        self.passphrases_asked.lock().unwrap().push(request.clone());
        Box::pin(async { None })
    }
}

impl Home {
    /// Makes a key in `~/.ssh` with `ssh-keygen`.
    fn key(&self, name: &str, passphrase: &str) -> PathBuf {
        let path = self.path().join(".ssh").join(name);
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-C", name, "-N", passphrase, "-f"])
            .arg(&path)
            .status()
            .expect("run ssh-keygen");
        assert!(status.success());
        path
    }

    /// Makes a key and authorizes it on `host`.
    fn authorized_key(&self, host: &Host, name: &str, passphrase: &str) -> PathBuf {
        let path = self.key(name, passphrase);
        let public = std::fs::read_to_string(path.with_extension("pub")).unwrap();
        host.authorize_key(TEST_USER, public.trim())
            .expect("authorize the key");
        path
    }

    async fn connect(
        &self,
        alias: &str,
        answers: &Arc<Answers>,
    ) -> Result<SshConnection, SshError> {
        let resolved = resolve(self, alias);
        assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
        connect(&resolved.target, answers.clone()).await
    }
}

/// The Host's public host key line (`ssh-ed25519 AAAA…`).
fn host_key(host: &Host) -> String {
    let output = host
        .exec("root", &["cat", "/etc/ssh/ssh_host_ed25519_key.pub"])
        .expect("read the host key");
    let line = String::from_utf8(output.stdout).unwrap();
    line.split_whitespace()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ")
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

async fn whoami(connection: &SshConnection) -> String {
    let output = connection.exec("id -un").await.expect("exec");
    assert_eq!(output.exit_status, Some(0), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// An alias whose settings come from an included file and a `Match host
/// user` block connects with them, checks the host key against its own
/// `UserKnownHostsFile`, and picks up edits on the next connect.
fn an_alias_connects_with_its_settings(distro: Distro) {
    let Some(host) = start(distro) else { return };
    let port = host.ssh_addr().port();
    let home = Home::with_config(
        "Include conf.d/*\n\
         Match host 127.0.0.1 user neno-test\n    IdentityFile ~/.ssh/id_lab\n\
         Host *\n    IdentitiesOnly yes\n    IdentityAgent none\n",
    );
    home.write(
        ".ssh/conf.d/lab",
        &format!(
            "Host lab\n    HostName 127.0.0.1\n    Port {port}\n    User {TEST_USER}\n\
             \x20   UserKnownHostsFile ~/.ssh/lab_known_hosts\n"
        ),
    );
    home.write(
        ".ssh/lab_known_hosts",
        &format!("[127.0.0.1]:{port} {}\n", host_key(&host)),
    );
    home.authorized_key(&host, "id_lab", "");
    home.key("id_stranger", "");

    runtime().block_on(async {
        let answers = Arc::new(Answers::default());
        let connection = home.connect("lab", &answers).await.expect("connect");
        assert_eq!(whoami(&connection).await, TEST_USER);
        assert_eq!(
            answers.host_keys_asked(),
            0,
            "the key is in UserKnownHostsFile"
        );
        connection.disconnect().await.expect("disconnect");

        // The next connect reads the edited file: the Match block now names
        // a key the Host doesn't accept.
        home.write(
            ".ssh/config",
            "Include conf.d/*\n\
             Match host 127.0.0.1 user neno-test\n    IdentityFile ~/.ssh/id_stranger\n\
             Host *\n    IdentitiesOnly yes\n    IdentityAgent none\n",
        );
        let error = home.connect("lab", &answers).await.expect_err("refused");
        let SshError::AuthenticationFailed { attempts, .. } = &error else {
            panic!("{error:?}")
        };
        let keys: Vec<&AuthMethod> = attempts
            .iter()
            .map(|attempt| &attempt.method)
            .filter(|method| matches!(method, AuthMethod::KeyFile(_)))
            .collect();
        assert_eq!(keys.len(), 1, "{error:?}");
        assert!(error.to_string().contains("id_stranger"), "{error}");
    });
    assert!(!home.ssh_config().neno_known_hosts.exists());
}

#[test]
fn an_alias_connects_with_its_settings_on_almalinux_9() {
    an_alias_connects_with_its_settings(Distro::AlmaLinux9);
}

#[test]
fn an_alias_connects_with_its_settings_on_centos_7() {
    an_alias_connects_with_its_settings(Distro::CentOS7);
}

/// An `ssh-agent` of our own, holding the given keys in order.
struct Agent {
    child: Child,
    socket: PathBuf,
}

impl Agent {
    fn start(socket: PathBuf, keys: &[&Path]) -> Agent {
        let child = Command::new("ssh-agent")
            .arg("-D")
            .arg("-a")
            .arg(&socket)
            .stdout(Stdio::null())
            .spawn()
            .expect("run ssh-agent");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !socket.exists() {
            assert!(Instant::now() < deadline, "ssh-agent did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        for key in keys {
            let status = Command::new("ssh-add")
                .arg("-q")
                .arg(key)
                .env("SSH_AUTH_SOCK", &socket)
                .env("SSH_ASKPASS_REQUIRE", "never")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("run ssh-add");
            assert!(status.success(), "ssh-add {}", key.display());
        }
        Agent { child, socket }
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn identity_files_use_the_agents_keys_like_ssh_on_almalinux_9() {
    let Some(host) = start(Distro::AlmaLinux9) else {
        return;
    };
    let port = host.ssh_addr().port();
    let home = Home::with_config("");
    let in_agent = home.authorized_key(&host, "id_in_agent", "");
    let not_accepted = home.key("id_not_accepted", "");
    let accepted = home.authorized_key(&host, "id_accepted", "");
    // An encrypted key: the agent holds it decrypted, so ssh never asks
    // for its passphrase. The Host doesn't accept it.
    let locked = home.key("id_locked", "a passphrase");
    let unlocked = home.dir.path().join("id_locked_copy");
    std::fs::copy(&locked, &unlocked).unwrap();
    assert!(
        Command::new("ssh-keygen")
            .args(["-q", "-p", "-P", "a passphrase", "-N", "", "-f"])
            .arg(&unlocked)
            .status()
            .unwrap()
            .success()
    );
    let agent = Agent::start(home.dir.path().join("agent.sock"), &[&in_agent, &unlocked]);
    // Another agent with six keys the Host doesn't accept (sshd's
    // MaxAuthTries), then one it does.
    let mut crowd: Vec<PathBuf> = (0..6)
        .map(|n| home.key(&format!("id_stranger{n}"), ""))
        .collect();
    let last = home.authorized_key(&host, "id_last", "");
    crowd.push(last.clone());
    let crowd: Vec<&Path> = crowd.iter().map(PathBuf::as_path).collect();
    let crowded = Agent::start(home.dir.path().join("crowded.sock"), &crowd);
    // The private keys of `id_in_agent` and `id_last` live only in agents.
    std::fs::remove_file(&in_agent).unwrap();
    std::fs::remove_file(&last).unwrap();

    let config = |agent: &Agent, settings: String| {
        home.write(
            ".ssh/config",
            &format!(
                "Host lab\n    HostName 127.0.0.1\n    Port {port}\n    User {TEST_USER}\n\
                 \x20   IdentityAgent {}\n{settings}",
                agent.socket.display()
            ),
        )
    };
    let write_config = |settings: &str| config(&agent, settings.to_owned());

    runtime().block_on(async {
        // IdentitiesOnly: the agent's other keys aren't offered, not even
        // the one the Host would accept.
        write_config(&format!(
            "    IdentitiesOnly yes\n    IdentityFile {}\n",
            not_accepted.display()
        ));
        let answers = Arc::new(Answers::default());
        let error = home.connect("lab", &answers).await.expect_err("refused");
        assert!(
            matches!(error, SshError::AuthenticationFailed { .. }),
            "{error:?}"
        );

        // Without it, they are.
        write_config(&format!(
            "    IdentitiesOnly no\n    IdentityFile {}\n",
            not_accepted.display()
        ));
        let connection = home.connect("lab", &answers).await.expect("connect");
        assert_eq!(whoami(&connection).await, TEST_USER);

        // With IdentitiesOnly, a key file's key in the agent is used: only
        // the public key needs to be on disk.
        write_config(&format!(
            "    IdentitiesOnly yes\n    IdentityFile {}.pub\n",
            in_agent.display()
        ));
        let connection = home.connect("lab", &answers).await.expect("connect");
        assert_eq!(whoami(&connection).await, TEST_USER);

        // A key the agent already offered isn't loaded from its file again,
        // so its passphrase isn't asked.
        write_config(&format!(
            "    IdentitiesOnly yes\n    IdentityFile {}\n    IdentityFile {}\n",
            locked.display(),
            accepted.display()
        ));
        let connection = home.connect("lab", &answers).await.expect("connect");
        assert_eq!(whoami(&connection).await, TEST_USER);
        assert_eq!(answers.passphrases_asked(), vec![]);

        // The agent's key for the identity file is offered before its six
        // other keys, which would use up the Host's MaxAuthTries.
        config(
            &crowded,
            format!("    IdentityFile {}.pub\n", last.display()),
        );
        let connection = home.connect("lab", &answers).await.expect("connect");
        assert_eq!(whoami(&connection).await, TEST_USER);
    });
}
