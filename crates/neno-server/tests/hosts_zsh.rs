//! On every container Host, over real SSH: the Host's own zsh, with neno's
//! shell integration, starts up and draws its prompts as a plain login zsh
//! does, and reports them; its commands reach the Session's own history and
//! the user's history file. With a plain `~/.zshrc`, with oh-my-zsh, and
//! with Powerlevel10k and its instant prompt (not on CentOS 7, whose zsh
//! 5.0 Powerlevel10k doesn't support). The images carry pinned copies of
//! both in `/opt/neno-zsh/`.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1`, and needs `NENO_SERVER_BIN`
//! pointing at a static `neno-server`. `cargo xtask ci hosts` sets both.

mod common;

use std::time::{Duration, Instant};

use common::ssh::{SERVER, Ssh, list, screen_without_banners};
use neno_test_hosts::{Distro, TEST_USER};

/// A `~/.zshrc` to test with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Setup {
    /// A prompt that shows the exit status; zsh writes its history file on
    /// exit.
    Plain,
    /// oh-my-zsh's own template with its default theme; oh-my-zsh turns on
    /// share_history.
    OhMyZsh,
    /// Powerlevel10k's lean configuration with its instant prompt, and
    /// inc_append_history_time.
    Powerlevel10k,
}

impl Setup {
    fn zshrc(self) -> &'static str {
        match self {
            Setup::Plain => {
                "PS1='[%?] %~ $ '\nHISTFILE=~/.zsh_history\nSAVEHIST=100\nHISTSIZE=100\n"
            }
            Setup::OhMyZsh => {
                "export ZSH=/opt/neno-zsh/ohmyzsh\nZSH_THEME=robbyrussell\nplugins=(git)\n\
                 zstyle ':omz:update' mode disabled\nsource $ZSH/oh-my-zsh.sh\n"
            }
            Setup::Powerlevel10k => {
                "if [[ -r ${XDG_CACHE_HOME:-$HOME/.cache}/p10k-instant-prompt-${(%):-%n}.zsh ]]; then\n\
                 \x20 source ${XDG_CACHE_HOME:-$HOME/.cache}/p10k-instant-prompt-${(%):-%n}.zsh\n\
                 fi\n\
                 POWERLEVEL9K_DISABLE_GITSTATUS=true\n\
                 POWERLEVEL9K_DISABLE_CONFIGURATION_WIZARD=true\n\
                 source /opt/neno-zsh/powerlevel10k/powerlevel10k.zsh-theme\n\
                 source /opt/neno-zsh/powerlevel10k/config/p10k-lean.zsh\n\
                 POWERLEVEL9K_RIGHT_PROMPT_ELEMENTS=(${POWERLEVEL9K_RIGHT_PROMPT_ELEMENTS:#time})\n\
                 HISTFILE=~/.zsh_history\nSAVEHIST=100\nHISTSIZE=100\n\
                 setopt inc_append_history_time\n"
            }
        }
    }

    /// Whether a screen line is a prompt this setup draws.
    fn is_prompt(self, line: &str) -> bool {
        match self {
            Setup::Plain => line.contains("$ ") || line.ends_with('$'),
            Setup::OhMyZsh => line.contains('➜'),
            Setup::Powerlevel10k => line.contains('❯') || line.trim_start().starts_with('>'),
        }
    }

    /// How many times `~/.zsh_history` holds a command the two shells ran,
    /// before either exits: zsh writes it at each command but on exit only
    /// without oh-my-zsh or Powerlevel10k's options, and neno's Session
    /// adds its commands then.
    fn saved_copies(self) -> usize {
        match self {
            Setup::Plain => 1,
            Setup::OhMyZsh | Setup::Powerlevel10k => 2,
        }
    }
}

/// The commands of a zsh history, one per line, without extended
/// history's `: <start>:<elapsed>;` in front.
fn commands_in(history: &str) -> Vec<&str> {
    history
        .lines()
        .map(|line| match line.strip_prefix(": ") {
            Some(rest) => rest.split_once(';').map_or(line, |(_, command)| command),
            None => line,
        })
        .collect()
}

/// Waits until `done` holds for what `command` prints on the Host.
fn wait_on_host(ssh: &Ssh, what: &str, command: &str, done: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let output = ssh.run(command);
        if done(&output) {
            return output;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}: {output}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The number of prompts the Session has reported.
fn prompts_reported(ssh: &Ssh, session: &str) -> u64 {
    list(ssh)
        .iter()
        .find(|entry| entry["session_id"] == session)
        .and_then(|entry| entry["prompt"]["prompts"].as_u64())
        .unwrap_or(0)
}

/// The Host's zsh with neno's integration, against the same zsh started as
/// a plain login shell, both reading the distribution's own start-up files
/// plus `setup`'s `~/.zshrc`: the same screen after the same lines. Then
/// neno's Session has reported its prompts, kept its history, and has a
/// `neno` command; with a plain `~/.zshrc` both shells also end up in the
/// same state, and the prompt hooks' cost is measured on this zsh.
fn check_zsh_integration_over_ssh(distro: Distro, setup: Setup) {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let ssh = Ssh::connect(distro);
    let zshrc = ssh.dir.join("zshrc");
    // The shells wait until both are attached, so the screens show
    // everything from the first prompt on.
    std::fs::write(
        &zshrc,
        format!(
            "until [[ -e ~/.go ]]; do sleep 0.1; done\n{}export NENO_TEST_RC=read\n",
            setup.zshrc()
        ),
    )
    .unwrap();
    ssh.host
        .copy_in(&zshrc, &format!("/home/{TEST_USER}/.zshrc"), TEST_USER)
        .unwrap();
    let zsh = ssh.run("command -v zsh").trim().to_owned();
    ssh.run(&format!(
        "mkdir ~/plain ~/real; ln -s {zsh} ~/plain/zsh-plain; ln -s real ~/link"
    ));
    let create = |shell: &str| {
        ssh.run(&format!("SHELL={shell} {SERVER} session create"))
            .trim()
            .to_owned()
    };

    if setup == Setup::Plain {
        // Some distributions' zshrc runs compinit, which sets up completion
        // from scratch and writes ~/.zcompdump, or reads that file if it is
        // there; and the two shells start at once. A first zsh writes it.
        ssh.run("touch ~/.go; zsh -i -c true </dev/null >/dev/null 2>&1; rm ~/.go");
    }
    if setup == Setup::Powerlevel10k {
        // A first zsh writes the instant prompt the others start with.
        ssh.run("touch ~/.go");
        let first = create(&zsh);
        wait_on_host(
            &ssh,
            "Powerlevel10k's instant prompt",
            "ls ~/.cache/p10k-instant-prompt-*.zsh 2>/dev/null | wc -l",
            |count| count.trim() == "1",
        );
        ssh.run(&format!("{SERVER} session terminate {first}; rm ~/.go"));
    }

    let neno = create(&zsh);
    let plain = create("$HOME/plain/zsh-plain");
    let mut attaches = [ssh.attach(&neno), ssh.attach(&plain)];
    ssh.run("touch ~/.go");

    // The same lines, one per prompt, in both shells.
    let lines = [
        "sh -c 'exit 3'",
        "",
        "true",
        "cd ~/link && false",
        "echo done-$((6 * 7))",
    ];
    for attach in &mut attaches {
        for (typed, line) in lines.iter().enumerate() {
            attach.wait_for("a prompt", |_| {
                screen_without_banners(attach)
                    .lines()
                    .filter(|line| setup.is_prompt(line))
                    .count()
                    > typed
            });
            std::thread::sleep(Duration::from_millis(500));
            attach.type_bytes(format!("{line}\r").as_bytes());
        }
        attach.wait_for_line("the last command", |line| line == "done-42");
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let neno_screen = screen_without_banners(&attaches[0]);
        let plain_screen = screen_without_banners(&attaches[1]);
        if neno_screen == plain_screen {
            if setup == Setup::Plain {
                assert!(
                    neno_screen.contains(
                        "[3] ~ $\n[3] ~ $ true\n[0] ~ $ cd ~/link && false\n[1] ~/link $"
                    ),
                    "{neno_screen}"
                );
            }
            break;
        }
        assert!(
            Instant::now() < deadline,
            "neno's zsh shows\n{neno_screen}\nwhere plain zsh shows\n{plain_screen}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    let listed = list(&ssh);
    let session = listed
        .iter()
        .find(|entry| entry["session_id"] == neno)
        .unwrap();
    assert_eq!(session["prompt"]["shell"], "zsh", "{session}");
    assert_eq!(session["prompt"]["exit_status"], 0, "{session}");
    assert!(
        session["prompt"]["prompts"].as_u64() >= Some(6),
        "{session}"
    );
    assert_eq!(session["cwd"], format!("/home/{TEST_USER}/link"));

    // The Session's own history has its commands once each; the user's
    // file has them too.
    let session_history = ssh.run(&format!(
        "cat ~/.local/state/neno/machines/*/sessions/{neno}/shell/zsh_history"
    ));
    assert_eq!(
        commands_in(&session_history),
        [
            "sh -c 'exit 3'",
            "true",
            "cd ~/link && false",
            "echo done-$((6 * 7))"
        ],
        "{session_history}"
    );
    let history = ssh.run("cat ~/.zsh_history");
    assert_eq!(
        commands_in(&history)
            .iter()
            .filter(|command| **command == "cd ~/link && false")
            .count(),
        setup.saved_copies(),
        "{history}"
    );

    if setup == Setup::Plain {
        // The state after start-up.
        for (attach, name) in attaches.iter_mut().zip(["neno", "plain"]) {
            attach.type_bytes(format!("cd; {}\r", common::zsh::dump_state(name)).as_bytes());
        }
        wait_on_host(
            &ssh,
            "both shells' state",
            "ls ~/state-neno ~/state-plain 2>/dev/null | wc -l",
            |count| count.trim() == "2",
        );
        let dumps = ssh.run("cat ~/state-neno; echo '<<neno|plain>>'; cat ~/state-plain");
        let (neno_dump, plain_dump) = dumps.split_once("<<neno|plain>>\n").unwrap();
        common::zsh::assert_same_state(neno_dump, plain_dump);
        // zsh 5.0 says `typeset -x` for `export`.
        assert!(
            neno_dump
                .lines()
                .any(|line| line == "export NENO_TEST_RC=read"
                    || line == "typeset -x NENO_TEST_RC=read"),
            "{neno_dump}"
        );
    }

    let [mut attach, _] = attaches;
    attach.type_bytes(b"tr '\\0' ' ' </proc/$$/cmdline; echo\r");
    attach.wait_for_line("the shell's command line", |line| line == "-zsh");
    attach.type_bytes(b"neno version | grep release-id\r");
    attach.wait_for_line("neno's Release", |line| line.starts_with("release-id: "));
    if setup == Setup::Powerlevel10k {
        attach.type_bytes(b"echo instant-prompt=${+__p9k_instant_prompt_sourced}\r");
        attach.wait_for_line("whether the instant prompt ran", |line| {
            line == "instant-prompt=1"
        });
    }

    if setup == Setup::Plain {
        let before = prompts_reported(&ssh, &neno);
        attach.type_bytes(format!("{}\r", common::zsh::TIME_HOOKS).as_bytes());
        let line = attach.wait_for_line("the times taken", |line| {
            common::zsh::hook_and_fork(line).is_some()
        });
        let (hook, fork) = common::zsh::hook_and_fork(&line).unwrap();
        eprintln!(
            "{}: neno's zsh hooks take {hook:?} per prompt, a fork {fork:?}",
            distro.name()
        );
        assert!(hook < fork, "{hook:?} per prompt, a fork {fork:?}");
        // Each round reported a prompt.
        wait_on_host(&ssh, "the reports", "true", |_| {
            prompts_reported(&ssh, &neno) > before + 3000
        });
    }
}

#[test]
fn integrates_zsh_on_almalinux_8() {
    check_zsh_integration_over_ssh(Distro::AlmaLinux8, Setup::Plain);
}

#[test]
fn integrates_zsh_on_almalinux_9() {
    check_zsh_integration_over_ssh(Distro::AlmaLinux9, Setup::Plain);
}

#[test]
fn integrates_zsh_on_ubuntu_20_04() {
    check_zsh_integration_over_ssh(Distro::Ubuntu2004, Setup::Plain);
}

#[test]
fn integrates_zsh_on_ubuntu_24_04() {
    check_zsh_integration_over_ssh(Distro::Ubuntu2404, Setup::Plain);
}

#[test]
fn integrates_zsh_on_debian_11() {
    check_zsh_integration_over_ssh(Distro::Debian11, Setup::Plain);
}

#[test]
fn integrates_zsh_on_centos_7() {
    check_zsh_integration_over_ssh(Distro::CentOS7, Setup::Plain);
}

#[test]
fn integrates_oh_my_zsh_on_almalinux_8() {
    check_zsh_integration_over_ssh(Distro::AlmaLinux8, Setup::OhMyZsh);
}

#[test]
fn integrates_oh_my_zsh_on_almalinux_9() {
    check_zsh_integration_over_ssh(Distro::AlmaLinux9, Setup::OhMyZsh);
}

#[test]
fn integrates_oh_my_zsh_on_ubuntu_20_04() {
    check_zsh_integration_over_ssh(Distro::Ubuntu2004, Setup::OhMyZsh);
}

#[test]
fn integrates_oh_my_zsh_on_ubuntu_24_04() {
    check_zsh_integration_over_ssh(Distro::Ubuntu2404, Setup::OhMyZsh);
}

#[test]
fn integrates_oh_my_zsh_on_debian_11() {
    check_zsh_integration_over_ssh(Distro::Debian11, Setup::OhMyZsh);
}

#[test]
fn integrates_oh_my_zsh_on_centos_7() {
    check_zsh_integration_over_ssh(Distro::CentOS7, Setup::OhMyZsh);
}

#[test]
fn integrates_powerlevel10k_on_almalinux_8() {
    check_zsh_integration_over_ssh(Distro::AlmaLinux8, Setup::Powerlevel10k);
}

#[test]
fn integrates_powerlevel10k_on_almalinux_9() {
    check_zsh_integration_over_ssh(Distro::AlmaLinux9, Setup::Powerlevel10k);
}

#[test]
fn integrates_powerlevel10k_on_ubuntu_20_04() {
    check_zsh_integration_over_ssh(Distro::Ubuntu2004, Setup::Powerlevel10k);
}

#[test]
fn integrates_powerlevel10k_on_ubuntu_24_04() {
    check_zsh_integration_over_ssh(Distro::Ubuntu2404, Setup::Powerlevel10k);
}

#[test]
fn integrates_powerlevel10k_on_debian_11() {
    check_zsh_integration_over_ssh(Distro::Debian11, Setup::Powerlevel10k);
}
