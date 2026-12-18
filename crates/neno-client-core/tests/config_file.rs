//! The config file (ADR 0013): its Hosts, and the problems `neno config
//! check` and the window report, with line numbers.

use std::path::PathBuf;

use neno_client_core::config::{CheckContext, Config, Host, Location};
use neno_client_core::ssh::{AgentSocket, AuthMethod, Destination, LocalAccount, SshConfig};

fn parse(text: &str) -> Config {
    match Config::parse(text, &CheckContext::default()) {
        Ok(parsed) => parsed.config,
        Err(invalid) => panic!("invalid config: {invalid:?}"),
    }
}

#[test]
fn hosts_are_read_in_file_order() {
    let config = parse(
        r#"
# My Hosts.
[hosts.web]
address = "web.example.com"
user = "deploy"
port = 2222
identity-file = "~/.ssh/web_ed25519"

[hosts.dev] # just an alias from ~/.ssh/config
"#,
    );

    assert_eq!(
        config.hosts,
        vec![
            Host {
                name: "web".into(),
                address: Some("web.example.com".into()),
                user: Some("deploy".into()),
                port: Some(2222),
                identity_file: Some(PathBuf::from("~/.ssh/web_ed25519")),
                clipboard_write: true,
                theme: None,
            },
            Host::alias("dev"),
        ]
    );
}

#[test]
fn programs_on_a_host_may_write_the_clipboard_unless_it_is_turned_off() {
    let config = parse(
        "[hosts.trusted]\n[hosts.locked]\nclipboard-write = false\n[hosts.open]\nclipboard-write = true\n",
    );

    assert!(config.host("trusted").unwrap().clipboard_write);
    assert!(!config.host("locked").unwrap().clipboard_write);
    assert!(config.host("open").unwrap().clipboard_write);
    assert!(Host::alias("from-ssh-config").clipboard_write);
}

#[test]
fn clipboard_write_is_true_or_false() {
    let problems = problems("[hosts.web]\nclipboard-write = \"no\"\n");

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].0, 2);
    assert!(
        problems[0]
            .1
            .starts_with("hosts.web.clipboard-write: invalid type: string \"no\""),
        "{problems:?}"
    );
}

#[test]
fn a_host_without_an_address_connects_to_its_name() {
    let config =
        parse("[hosts.dev]\n[hosts.prod]\naddress = \"10.0.0.7\"\nuser = \"root\"\nport = 2200\n");

    assert_eq!(
        config.host("dev").unwrap().destination(),
        Destination::new("dev")
    );
    assert_eq!(
        config.host("prod").unwrap().destination(),
        Destination {
            host: "10.0.0.7".into(),
            user: Some("root".into()),
            port: Some(2200),
        }
    );
    assert!(config.host("nope").is_none());
}

#[test]
fn an_empty_file_is_the_default_config() {
    assert_eq!(parse(""), Config::default());
    assert!(parse("# nothing yet\n").hosts.is_empty());
}

/// Every problem in `text` as `(line, message)`; panics if it is valid.
fn problems(text: &str) -> Vec<(usize, String)> {
    let invalid =
        Config::parse(text, &CheckContext::default()).expect_err("the config should be invalid");
    assert!(invalid.errors().next().is_some());
    invalid
        .diagnostics
        .iter()
        .map(|problem| {
            (
                problem.location.expect("a line number").line,
                problem.message.clone(),
            )
        })
        .collect()
}

#[test]
fn a_syntax_error_has_its_line_and_column() {
    let invalid = Config::parse(
        "[hosts.web]\naddress = web.example.com\n",
        &CheckContext::default(),
    )
    .unwrap_err();

    assert_eq!(invalid.diagnostics.len(), 1);
    let problem = &invalid.diagnostics[0];
    assert!(problem.is_error());
    assert_eq!(
        problem.location,
        Some(Location {
            line: 2,
            column: 11
        })
    );
    assert!(problem.message.contains("quoted"), "{problem}");
    assert_eq!(invalid.to_string(), format!("line 2: {}", problem.message));
}

#[test]
fn a_host_defined_twice_is_an_error() {
    let problems = problems("[hosts.web]\nport = 22\n\n[hosts.web]\nuser = \"x\"\n");

    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].0, 4);
    assert!(problems[0].1.contains("duplicate"), "{problems:?}");
}

#[test]
fn unknown_keys_are_errors_that_list_the_known_ones() {
    let problems = problems(
        r#"
[hosts.web]
hostname = "web.example.com"

[colours]
"#,
    );

    assert_eq!(problems.len(), 2, "{problems:?}");
    assert_eq!(problems[0].0, 3);
    assert!(
        problems[0]
            .1
            .starts_with("hosts.web.hostname: unknown field `hostname`"),
        "{problems:?}"
    );
    assert!(problems[0].1.contains("`address`"), "{problems:?}");
    assert_eq!(problems[1].0, 5);
    assert!(
        problems[1]
            .1
            .starts_with("colours: unknown field `colours`"),
        "{problems:?}"
    );
    assert!(problems[1].1.contains("`hosts`"), "{problems:?}");
}

#[test]
fn every_bad_value_is_reported() {
    let problems = problems(
        r#"[hosts.a]
port = "22"

[hosts.b]
port = 0

[hosts.good]
address = "good.example.com"

[hosts.c]
port = 70000
user = 7
"#,
    );

    let lines: Vec<usize> = problems.iter().map(|(line, _)| *line).collect();
    assert_eq!(lines, [2, 5, 11, 12], "{problems:?}");
    assert!(
        problems[0]
            .1
            .starts_with("hosts.a.port: invalid type: string \"22\""),
        "{problems:?}"
    );
    for (_, message) in &problems[..3] {
        assert!(
            message.contains("a port number from 1 to 65535"),
            "{problems:?}"
        );
    }
    assert!(
        problems[3]
            .1
            .starts_with("hosts.c.user: invalid type: integer `7`"),
        "{problems:?}"
    );
}

#[test]
fn hosts_need_usable_names_addresses_and_users() {
    let problems = problems(
        r#"[hosts."my server"]

[hosts."db one"]
address = "db1.example.com"

[hosts.web]
address = "web example"

[hosts.x]
address = "-oProxyCommand=evil"

[hosts.y]
user = ""

[hosts.""]
address = "z"

[hosts.k]
identity-file = ""
"#,
    );

    assert_eq!(
        problems,
        [
            (
                1,
                "hosts.\"my server\": this name isn't a host name or ~/.ssh/config alias, so the Host needs an `address`"
                    .to_owned()
            ),
            (7, "hosts.web.address: an address can't contain spaces or control characters".to_owned()),
            (10, "hosts.x.address: an address can't start with `-`".to_owned()),
            (13, "hosts.y.user: the user name is empty".to_owned()),
            (15, "hosts.\"\": a Host's name can't be empty".to_owned()),
            (19, "hosts.k.identity-file: the path is empty".to_owned()),
        ]
    );
}

#[test]
fn hosts_must_be_tables() {
    let problems = problems("hosts = 5\n");

    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].0, 1);
    assert!(
        problems[0]
            .1
            .starts_with("hosts: invalid type: integer `5`"),
        "{problems:?}"
    );
}

/// A home directory with `~/.ssh/config`.
struct SshHome {
    dir: tempfile::TempDir,
}

impl SshHome {
    fn with_config(config: &str) -> SshHome {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".ssh")).unwrap();
        std::fs::write(dir.path().join(".ssh/config"), config).unwrap();
        SshHome { dir }
    }

    fn file(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    fn ssh_config(&self) -> SshConfig {
        SshConfig {
            path: self.file(".ssh/config"),
            local: LocalAccount {
                user: "alice".into(),
                home: self.dir.path().to_owned(),
                uid: 1000,
                host_name: "desk".into(),
            },
            neno_known_hosts: self.file("neno/known_hosts"),
        }
    }
}

const SSH_CONFIG: &str = "Host dev\n    HostName dev.example.com\n    User bob\n    Port 2200\n    IdentityFile ~/.ssh/dev_key\n";

#[test]
fn a_host_that_is_just_an_alias_takes_everything_from_ssh_config() {
    let home = SshHome::with_config(SSH_CONFIG);
    let config = parse("[hosts.dev]\n");

    let target = config
        .host("dev")
        .unwrap()
        .resolve(&home.ssh_config())
        .unwrap()
        .target;

    assert_eq!(
        (target.host.as_str(), target.user.as_str(), target.port),
        ("dev.example.com", "bob", 2200)
    );
    assert_eq!(
        target.auth,
        [
            AuthMethod::AgentKeys {
                socket: AgentSocket::Env,
                key_files: vec![home.file(".ssh/dev_key")],
            },
            AuthMethod::Agent(AgentSocket::Env),
            AuthMethod::KeyFile(home.file(".ssh/dev_key")),
            AuthMethod::KeyboardInteractive,
            AuthMethod::Password,
        ]
    );
}

#[test]
fn a_hosts_own_settings_win_over_ssh_config_like_ssh_options() {
    let home = SshHome::with_config(SSH_CONFIG);
    let config = parse(
        r#"[hosts.work]
address = "dev"
user = "carol"
port = 2300
identity-file = "~/.ssh/work_key"
"#,
    );

    let target = config
        .host("work")
        .unwrap()
        .resolve(&home.ssh_config())
        .unwrap()
        .target;

    assert_eq!(
        (target.host.as_str(), target.user.as_str(), target.port),
        ("dev.example.com", "carol", 2300)
    );
    // Like `ssh -i`: the Host's key file comes before ssh_config's, both
    // through the agent and as a file.
    assert_eq!(
        target.auth,
        [
            AuthMethod::AgentKeys {
                socket: AgentSocket::Env,
                key_files: vec![home.file(".ssh/work_key"), home.file(".ssh/dev_key")],
            },
            AuthMethod::Agent(AgentSocket::Env),
            AuthMethod::KeyFile(home.file(".ssh/work_key")),
            AuthMethod::KeyFile(home.file(".ssh/dev_key")),
            AuthMethod::KeyboardInteractive,
            AuthMethod::Password,
        ]
    );
}

#[test]
fn a_hosts_key_file_is_used_even_without_an_agent() {
    let home = SshHome::with_config("IdentityAgent none\n");
    let config = parse("[hosts.box]\nidentity-file = \"/keys/box\"\n");

    let target = config
        .host("box")
        .unwrap()
        .resolve(&home.ssh_config())
        .unwrap()
        .target;

    assert_eq!(target.host, "box");
    // Public keys come before passwords, as in ssh's default
    // PreferredAuthentications.
    assert_eq!(
        target.auth,
        [
            AuthMethod::KeyFile(PathBuf::from("/keys/box")),
            AuthMethod::KeyboardInteractive,
            AuthMethod::Password,
        ]
    );
}

#[test]
fn a_hosts_key_file_goes_through_the_agent_when_ssh_config_names_no_keys() {
    let home = SshHome::with_config("");
    let config = parse("[hosts.box]\nidentity-file = \"~/keys/box\"\n");

    let target = config
        .host("box")
        .unwrap()
        .resolve(&home.ssh_config())
        .unwrap()
        .target;

    assert_eq!(
        target.auth,
        [
            AuthMethod::AgentKeys {
                socket: AgentSocket::Env,
                key_files: vec![home.file("keys/box")],
            },
            AuthMethod::Agent(AgentSocket::Env),
            AuthMethod::KeyFile(home.file("keys/box")),
            AuthMethod::KeyboardInteractive,
            AuthMethod::Password,
        ]
    );
}
