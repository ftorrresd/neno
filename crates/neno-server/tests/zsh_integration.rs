//! zsh shell integration: a Session's zsh starts as `-zsh` with `ZDOTDIR`
//! naming a private directory that holds only neno's `.zshenv`, which hands
//! `ZDOTDIR` back, reads the user's `.zshenv` and installs neno's hooks;
//! zsh then reads the user's other start-up files itself. At each prompt
//! the hooks tell the worker, over a private channel, where the shell is
//! and how the last command ended, and hand the commands over for the
//! Session's own history and the user's history file. The user's files are
//! never edited.
//!
//! Skipped where zsh isn't installed (the container Hosts all have it).

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::zsh::{assert_same_state, dump_state};
use common::{Sandbox, proc_list};

/// The zsh to test with, if this machine has one.
fn zsh() -> Option<PathBuf> {
    let found = ["/bin/zsh", "/usr/bin/zsh"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.exists());
    if found.is_none() {
        eprintln!("skipped: no zsh on this machine");
    }
    found
}

fn write(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(path, text).unwrap();
}

/// A sandbox whose login shell is zsh, with a `~/.zshrc` that gives a
/// predictable prompt.
fn zsh_sandbox(zsh: &Path) -> Sandbox {
    let sandbox = Sandbox::new();
    write(&sandbox.home.join(".zshrc"), "PS1='$ '\n");
    sandbox.set_shell(zsh);
    sandbox
}

/// The same zsh under another name: a plain login shell to neno.
fn plain_zsh(sandbox: &Sandbox, zsh: &Path) -> PathBuf {
    let path = sandbox.root.join("plain/zsh-plain");
    if !path.exists() {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(zsh, &path).unwrap();
    }
    path
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

#[test]
fn zsh_starts_with_neno_s_zdotdir_and_reads_the_user_s_files_itself() {
    let Some(zsh) = zsh() else { return };
    let sandbox = zsh_sandbox(&zsh);
    fs::remove_file(sandbox.home.join(".zshrc")).unwrap();
    // The user's .zshenv moves the other files, as many setups do.
    write(
        &sandbox.home.join(".zshenv"),
        "read=(zshenv)\nZDOTDIR=$HOME/.config/zsh\n",
    );
    let conf = sandbox.home.join(".config/zsh");
    write(&conf.join(".zprofile"), "read+=(zprofile)\n");
    write(&conf.join(".zshrc"), "PS1='$ '\nread+=(zshrc)\n");
    write(&conf.join(".zlogin"), "read+=(zlogin)\n");
    // Not read: they are not where ZDOTDIR points.
    write(&sandbox.home.join(".zshrc"), "read+=(home-zshrc)\n");
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let shell = attacher.shell_pid();

    assert_eq!(proc_list(shell, "cmdline"), ["-zsh"]);
    let env = proc_list(shell, "environ");
    let zdotdir = env
        .iter()
        .find_map(|var| var.strip_prefix("ZDOTDIR="))
        .expect("zsh starts with ZDOTDIR set");
    assert!(
        Path::new(zdotdir).starts_with(sandbox.session_dir(&session).unwrap()),
        "ZDOTDIR={zdotdir} is not in the Session's private directory"
    );

    attacher.type_bytes(
        b"print -r -- \"read=${(j:,:)read} login=${options[login]}\"; \
          print -r -- \"zdotdir=$ZDOTDIR\"; \
          print -r -- \"exported=${(M)${(f)\"$(env)\"}:#ZDOTDIR=*}\"\n",
    );
    attacher.wait_for_line("the files read", |line| {
        line == "read=zshenv,zprofile,zshrc,zlogin login=on"
    });
    // The user's ZDOTDIR, not exported: neno's is gone from the environment.
    let zdotdir = format!("zdotdir={}", conf.display());
    attacher.wait_for_line("ZDOTDIR", |line| line == zdotdir);
    attacher.wait_for_line("the environment", |line| line == "exported=");
}

#[test]
fn zsh_without_a_zdotdir_of_its_own_reads_the_files_in_home() {
    let Some(zsh) = zsh() else { return };
    let sandbox = zsh_sandbox(&zsh);
    write(&sandbox.home.join(".zshrc"), "PS1='$ '\nrc=read\n");
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    attacher.shell_pid();
    attacher.type_bytes(b"print -r -- \"rc=$rc zdotdir=${ZDOTDIR-unset}\"\n");
    attacher.wait_for_line("the shell's startup state", |line| {
        line == "rc=read zdotdir=unset"
    });
}

/// Start-up files that set a bit of everything.
const STARTUP_FILES: &[(&str, &str)] = &[
    (
        ".zshenv",
        "export EDITOR=vi\ntypeset -U path\npath=(~/bin $path)\n",
    ),
    (".zprofile", "export PAGER=less\n"),
    (
        ".zshrc",
        "PS1='$ '\nHISTFILE=~/.zsh_history\nSAVEHIST=100\nHISTSIZE=100\n\
         setopt hist_ignore_space extended_glob no_beep\nunsetopt auto_cd\n\
         alias ll='ls -l'\ngreet() { echo hello }\ntypeset -A table=(a 1 b 2)\n\
         bindkey -e\nTRAPUSR2() { : }\nzstyle ':completion:*' menu select\n",
    ),
    (".zlogin", "logged_in=yes\n"),
];

#[test]
fn zsh_starts_up_like_a_plain_login_zsh() {
    let Some(zsh) = zsh() else { return };
    let sandbox = zsh_sandbox(&zsh);
    for (name, text) in STARTUP_FILES {
        write(&sandbox.home.join(name), text);
    }
    let plain_zsh = plain_zsh(&sandbox, &zsh);
    let neno = sandbox.create_session();
    let plain = sandbox.create_session_with(|command| {
        command.env("SHELL", &plain_zsh);
    });
    for (session, name) in [(&neno, "neno"), (&plain, "plain")] {
        let mut attacher = sandbox.attach(session);
        attacher.shell_pid();
        attacher.type_bytes(format!("{}\n", dump_state(name)).as_bytes());
        common::wait_for("the shell's state", || {
            sandbox
                .home
                .join(format!("state-{name}"))
                .exists()
                .then_some(())
        });
    }
    let dump = |name: &str| read(&sandbox.home.join(format!("state-{name}")));
    let (neno_dump, plain_dump) = (dump("neno"), dump("plain"));
    assert_same_state(&neno_dump, &plain_dump);
    // The files were read at all.
    for wanted in [
        "export EDITOR=vi",
        "export PAGER=less",
        "typeset logged_in=yes",
        "alias ll='ls -l'",
        "setopt extendedglob",
    ] {
        assert!(neno_dump.lines().any(|line| line == wanted), "{wanted}");
    }
    assert!(neno_dump.contains("function greet "), "{neno_dump}");
    assert!(!neno_dump.contains("ZDOTDIR"), "{neno_dump}");
}

#[test]
fn each_prompt_tells_the_worker_how_the_last_command_ended_and_where_the_shell_is() {
    let Some(zsh) = zsh() else { return };
    let sandbox = zsh_sandbox(&zsh);
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    attacher.shell_pid();
    let (first, _) = sandbox.next_prompt(&session, 0);
    assert_eq!(sandbox.listed(&session).unwrap()["prompt"]["shell"], "zsh");

    // The directory as the shell names it, through a symbolic link.
    fs::create_dir(sandbox.home.join("real")).unwrap();
    std::os::unix::fs::symlink("real", sandbox.home.join("link")).unwrap();
    attacher.type_bytes(b"cd ~/link && (exit 3)\n");
    let ((prompts, status), cwd) = sandbox.next_prompt(&session, first.0);
    assert_eq!(status, 3);
    assert_eq!(cwd, sandbox.home.join("link").to_str().unwrap());

    // An empty command line is a prompt too; it keeps the status.
    attacher.type_bytes(b"\n");
    let ((again, status), _) = sandbox.next_prompt(&session, prompts);
    assert_eq!((again, status), (prompts + 1, 3));
    attacher.type_bytes(b"true\n");
    let ((_, status), _) = sandbox.next_prompt(&session, again);
    assert_eq!(status, 0);
}

/// The Session's own zsh history file.
fn session_history(sandbox: &Sandbox, session: &str) -> PathBuf {
    sandbox
        .session_dir(session)
        .unwrap()
        .join("shell/zsh_history")
}

/// Commands whose history depends on the user's options: a hidden one
/// (`hist_ignore_space`), ones `HISTORY_IGNORE` and the user's
/// `zshaddhistory` hook keep out of the file, a repeat (`hist_ignore_dups`)
/// and a command on several lines.
const COMMANDS: &[&str] = &[
    "echo one",
    " echo hidden",
    "echo one",
    "ls >/dev/null",
    "secret stuff",
    "unsaved stuff",
    "for i in 1 2; do\necho $i\ndone",
    "echo two",
];

/// What zsh saves of [`COMMANDS`], as it writes its history file.
const SAVED: &str = "echo one\nfor i in 1 2; do\\\necho $i\\\ndone\necho two\n";

/// History options of a `~/.zshrc`, before the line that says when zsh
/// writes the file.
const HISTORY_OPTIONS: &str = "PS1='$ '\nHISTFILE=~/.zsh_history\nSAVEHIST=100\nHISTSIZE=100\n\
     setopt hist_ignore_space hist_ignore_dups\nHISTORY_IGNORE='(ls *|secret *)'\n\
     zshaddhistory() { [[ $1 != unsaved* ]] }\n";

/// The commands of a zsh history file, without extended history's
/// `: <start>:<elapsed>;` in front.
fn commands_in(history: &str) -> String {
    history
        .split_inclusive('\n')
        .map(|line| match line.strip_prefix(": ") {
            Some(rest) => rest.split_once(';').map_or(line, |(_, command)| command),
            None => line,
        })
        .collect()
}

#[test]
fn zsh_that_writes_its_history_on_exit_gets_each_command_into_both_files_at_once() {
    let Some(zsh) = zsh() else { return };
    // zsh rewrites the file on exit, or with append_history adds to it.
    for option in ["no_append_history", "append_history"] {
        let sandbox = zsh_sandbox(&zsh);
        write(
            &sandbox.home.join(".zshrc"),
            &format!("{HISTORY_OPTIONS}setopt {option}\n"),
        );
        write(&sandbox.home.join(".zsh_history"), "from before\n");
        let session = sandbox.create_session();
        let mut attacher = sandbox.attach(&session);

        sandbox.run_commands(&session, &mut attacher, COMMANDS);

        assert_eq!(
            read(&session_history(&sandbox, &session)),
            SAVED,
            "{option}"
        );
        // The user's file has them while the Session runs, after what it had.
        assert_eq!(
            read(&sandbox.home.join(".zsh_history")),
            format!("from before\n{SAVED}"),
            "{option}"
        );

        // On exit zsh writes nothing twice.
        attacher.type_bytes(b"exit\n");
        attacher.wait();
        assert_eq!(
            read(&sandbox.home.join(".zsh_history")),
            format!("from before\n{SAVED}exit\n"),
            "{option}"
        );
    }
}

#[test]
fn zsh_that_writes_its_history_at_each_command_shares_it_with_the_session() {
    let Some(zsh) = zsh() else { return };
    for option in [
        "share_history",
        "inc_append_history",
        "inc_append_history_time",
    ] {
        let sandbox = zsh_sandbox(&zsh);
        write(
            &sandbox.home.join(".zshrc"),
            &format!("{HISTORY_OPTIONS}setopt {option}\n"),
        );
        let session = sandbox.create_session();
        let mut attacher = sandbox.attach(&session);

        sandbox.run_commands(&session, &mut attacher, COMMANDS);

        // zsh wrote the user's file itself, once each.
        let user = read(&sandbox.home.join(".zsh_history"));
        assert_eq!(commands_in(&user), SAVED, "{option}");
        // And the same lines went to the Session's history.
        assert_eq!(read(&session_history(&sandbox, &session)), user, "{option}");
    }
}

#[test]
fn another_shell_writing_the_history_file_meanwhile_stays_out_of_the_session_s_history() {
    let Some(zsh) = zsh() else { return };
    for option in ["share_history", "inc_append_history_time"] {
        let sandbox = zsh_sandbox(&zsh);
        write(
            &sandbox.home.join(".zshrc"),
            &format!("{HISTORY_OPTIONS}setopt {option}\n"),
        );
        let session = sandbox.create_session();
        let mut attacher = sandbox.attach(&session);
        let history = sandbox.home.join(".zsh_history");
        // Another terminal's zsh adds a command while this one runs one.
        sandbox.run_commands(
            &session,
            &mut attacher,
            &[
                "echo one",
                "sleep 0.5; echo 'elsewhere' >>~/.zsh_history; sleep 0.5",
                "echo two",
            ],
        );
        let session_commands = commands_in(&read(&session_history(&sandbox, &session)));
        assert_eq!(
            session_commands,
            "echo one\nsleep 0.5; echo 'elsewhere' >>~/.zsh_history; sleep 0.5\necho two\n",
            "{option}: {}",
            read(&history)
        );
    }
}

#[test]
fn another_shell_holding_the_history_file_s_lock_keeps_no_command_from_the_session_s_history() {
    let Some(zsh) = zsh() else { return };
    for option in [
        "share_history",
        "inc_append_history",
        "inc_append_history_time",
    ] {
        let sandbox = zsh_sandbox(&zsh);
        write(
            &sandbox.home.join(".zshrc"),
            &format!("{HISTORY_OPTIONS}setopt {option}\n"),
        );
        let session = sandbox.create_session();
        let mut attacher = sandbox.attach(&session);
        sandbox.run_commands(&session, &mut attacher, &["echo one"]);
        // Another terminal's zsh holds the lock while this one's commands
        // finish (zsh's own lock: a symbolic link naming its holder), so
        // zsh puts off writing them; then it lets go.
        let lock = sandbox.home.join(".zsh_history.LOCK");
        std::os::unix::fs::symlink("/pid-1/host-elsewhere", &lock).unwrap();
        sandbox.run_commands(&session, &mut attacher, &["echo two", "echo three"]);
        // The Session's history has them as soon as their prompt is
        // reported: a Recovery now gets them back.
        assert_eq!(
            commands_in(&read(&session_history(&sandbox, &session))),
            "echo one\necho two\necho three\n",
            "{option}"
        );
        fs::remove_file(&lock).unwrap();
        sandbox.run_commands(&session, &mut attacher, &["echo four"]);

        let expected = "echo one\necho two\necho three\necho four\n";
        assert_eq!(
            commands_in(&read(&session_history(&sandbox, &session))),
            expected,
            "{option}"
        );
        // The user's file has each of them once.
        assert_eq!(
            commands_in(&read(&sandbox.home.join(".zsh_history"))),
            expected,
            "{option}"
        );
    }
}

#[test]
fn without_a_history_file_the_session_still_keeps_its_history() {
    let Some(zsh) = zsh() else { return };
    // zsh's own defaults (no HISTFILE, SAVEHIST 0), and a SAVEHIST of 0
    // that keeps zsh from writing HISTFILE.
    for rc in [
        "PS1='$ '\nsetopt hist_ignore_space\n",
        "PS1='$ '\nHISTFILE=~/.zsh_history\nSAVEHIST=0\nsetopt hist_ignore_space share_history\n",
    ] {
        let sandbox = zsh_sandbox(&zsh);
        write(&sandbox.home.join(".zshrc"), rc);
        let session = sandbox.create_session();
        let mut attacher = sandbox.attach(&session);
        sandbox.run_commands(
            &session,
            &mut attacher,
            &["echo one", " echo hidden", "echo two"],
        );
        assert_eq!(
            read(&session_history(&sandbox, &session)),
            "echo one\necho two\n",
            "{rc}"
        );
        assert!(!sandbox.home.join(".zsh_history").exists(), "{rc}");
    }
}

#[test]
fn extended_history_keeps_its_timestamps() {
    let Some(zsh) = zsh() else { return };
    let sandbox = zsh_sandbox(&zsh);
    write(
        &sandbox.home.join(".zshrc"),
        "PS1='$ '\nHISTFILE=~/.zsh_history\nSAVEHIST=100\nsetopt extended_history\n",
    );
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    sandbox.run_commands(&session, &mut attacher, &["echo one"]);
    let history = read(&session_history(&sandbox, &session));
    let (stamp, command) = history.split_once(';').unwrap();
    assert!(
        stamp.starts_with(": ") && stamp[2..].split(':').all(|n| n.parse::<u64>().is_ok()),
        "{history}"
    );
    assert_eq!(command, "echo one\n");
    assert_eq!(read(&sandbox.home.join(".zsh_history")), history);
}

#[test]
fn the_session_s_own_history_is_deleted_when_the_session_ends() {
    let Some(zsh) = zsh() else { return };
    let sandbox = zsh_sandbox(&zsh);
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    sandbox.run_commands(&session, &mut attacher, &["echo kept"]);
    let history = session_history(&sandbox, &session);
    assert_eq!(read(&history), "echo kept\n");

    attacher.type_bytes(b"exit\n");
    attacher.wait();
    assert!(!history.exists());
}

#[test]
fn a_recovered_session_s_zsh_gets_the_session_s_history_and_directory_back() {
    let Some(zsh) = zsh() else { return };
    let sandbox = Sandbox::booted();
    sandbox.set_shell(&zsh);
    write(
        &sandbox.home.join(".zshrc"),
        "PS1='$ '\nHISTFILE=~/.zsh_history\nSAVEHIST=100\nHISTSIZE=100\n",
    );
    write(&sandbox.home.join(".zsh_history"), "from before\n");
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    attacher.shell_pid();
    sandbox.run_commands(
        &session,
        &mut attacher,
        &["mkdir ~/work && cd ~/work", "echo one", "echo two"],
    );
    drop(attacher);
    let history = session_history(&sandbox, &session);
    let before = read(&history);

    // The debug attach Recovers the Session after the reboot.
    sandbox.reboot();
    let mut attacher = sandbox.attach(&session);
    attacher.wait_for_line("the Recovery banner", |line| {
        line.ends_with("Its command history is back. Nothing was run again.")
    });
    attacher.shell_pid();
    // The two commands before the one that just ran.
    attacher.type_bytes(b"fc -ln -3 -2 | tr '\\n' ,; echo\n");
    attacher.wait_for_line("the restored history", |line| line == "echo one,echo two,");
    let pwd = format!("pwd={}/work", sandbox.home.display());
    attacher.type_bytes(b"print -r -- pwd=$PWD\n");
    attacher.wait_for_line("the directory", |line| line == pwd);
    // Nothing went to either file twice.
    sandbox.run_commands(&session, &mut attacher, &["echo three"]);
    let after = read(&history);
    let added = after.strip_prefix(&before).unwrap();
    assert!(
        !added.contains("echo one") && added.ends_with("echo three\n"),
        "{after}"
    );
    let user = read(&sandbox.home.join(".zsh_history"));
    assert_eq!(user.matches("echo one\n").count(), 1, "{user}");
}

#[test]
fn sessions_have_a_neno_command_and_path_is_left_alone() {
    let Some(zsh) = zsh() else { return };
    let sandbox = zsh_sandbox(&zsh);
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let shell = attacher.shell_pid();
    let release = proc_list(shell, "environ")
        .into_iter()
        .find_map(|var| var.strip_prefix("NENO_RELEASE_ID=").map(str::to_owned))
        .unwrap();

    attacher.type_bytes(b"whence -w neno\n");
    attacher.wait_for_line("neno's type", |line| line == "neno: function");
    attacher.type_bytes(b"neno version | grep release-id\n");
    attacher.wait_for_line("the Release", |line| {
        line == format!("release-id: {release}")
    });
    attacher.type_bytes(b"neno no-such-thing 2>/dev/null; echo \"status=$?\"\n");
    attacher.wait_for_line("an unknown command's status", |line| line == "status=2");
    // PATH is what the login files made it (the plain-shell comparison
    // checks it against zsh without neno).
    attacher.type_bytes(b"echo \"path=$PATH\"\n");
    let path = attacher.wait_for_line("PATH", |line| line.starts_with("path="));
    let state = sandbox.session_dir(&session).unwrap();
    assert!(
        !path.contains(state.to_str().unwrap()) && !path.contains(&release),
        "{path}"
    );
}

/// How many prompts (lines with `$ `, or ending in `$`) a screen shows.
fn prompts_drawn(screen: &str) -> usize {
    common::bash::prompts_drawn(screen)
}

/// Types the same lines into neno's zsh and into a plain login zsh, both
/// started with `zshrc` as `~/.zshrc`, and checks that both screens end up
/// the same. Returns neno's screen and its raw output.
fn same_screen_as_plain_zsh(zsh: &Path, zshrc: &str, lines: &[&str]) -> (String, Vec<u8>) {
    let sandbox = zsh_sandbox(zsh);
    // The shells wait until both are attached, so the screens show
    // everything from the first prompt on.
    write(
        &sandbox.home.join(".zshrc"),
        &format!("until [[ -e ~/.go ]]; do sleep 0.05; done\n{zshrc}"),
    );
    let plain_shell = plain_zsh(&sandbox, zsh);
    let neno = sandbox.create_session();
    let plain = sandbox.create_session_with(|command| {
        command.env("SHELL", &plain_shell);
    });
    let mut attachers = [sandbox.attach(&neno), sandbox.attach(&plain)];
    for attacher in &attachers {
        common::wait_for("the attach banner", || {
            attacher.stderr.text().contains("[attached").then_some(())
        });
    }
    write(&sandbox.home.join(".go"), "");
    for attacher in &mut attachers {
        for (typed, line) in lines.iter().chain(&["echo done-$((6 * 7))"]).enumerate() {
            common::wait_for("a prompt", || {
                (prompts_drawn(&attacher.screen()) > typed).then_some(())
            });
            attacher.type_bytes(format!("{line}\n").as_bytes());
        }
        attacher.wait_for_line("the last command", |line| line == "done-42");
    }
    let deadline = Instant::now() + common::TIMEOUT;
    loop {
        let [neno_screen, plain_screen] = [attachers[0].screen(), attachers[1].screen()];
        if neno_screen == plain_screen {
            return (neno_screen, attachers[0].stdout.bytes());
        }
        assert!(
            Instant::now() < deadline,
            "neno's zsh shows\n{neno_screen}\nwhere plain zsh shows\n{plain_screen}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_prompt_and_the_user_s_hooks_see_the_exit_status_as_without_neno() {
    let Some(zsh) = zsh() else { return };
    let (screen, output) = same_screen_as_plain_zsh(
        &zsh,
        "setopt prompt_subst\nPS1='[%? ${pipestatus[*]}|$hook_saw] $ '\n\
         user_hook() { hook_saw=\"$? ${pipestatus[*]}\" }\n\
         precmd_functions+=(user_hook)\n",
        &["(exit 3)", "", "true | (exit 4)", "false", "true"],
    );
    assert!(
        screen.contains(
            "[3 3|3 3] $\n[3 3|3 3] $ true | (exit 4)\n[4 0 4|4 0 4] $ false\n[1 1|1 1] $ true"
        ),
        "{screen}"
    );
    // Nothing in-band: no OSC 133 prompt marks, no OSC 7 directories.
    assert!(
        !output
            .windows(6)
            .any(|w| w == b"\x1b]133;" || w.starts_with(b"\x1b]7;")),
        "{output:?}"
    );
}

#[test]
fn the_prompt_hooks_cost_less_than_a_fork() {
    let Some(zsh) = zsh() else { return };
    for rc in [
        // zsh writes the history file on exit: neno's hook hands the
        // commands over through zsh's own writer.
        "PS1='$ '\nHISTFILE=~/.zsh_history\nSAVEHIST=100\n",
        // zsh writes it at each command: neno's hooks note where.
        "PS1='$ '\nHISTFILE=~/.zsh_history\nSAVEHIST=100\nsetopt share_history\n",
    ] {
        let sandbox = zsh_sandbox(&zsh);
        write(&sandbox.home.join(".zshrc"), rc);
        let session = sandbox.create_session();
        let mut attacher = sandbox.attach(&session);
        let (before, _) = sandbox.next_prompt(&session, 0).0;
        attacher.type_bytes(format!("{}\n", common::zsh::TIME_HOOKS).as_bytes());
        let line = attacher.wait_for_line("the times taken", |line| {
            common::zsh::hook_and_fork(line).is_some()
        });
        let (hook, fork) = common::zsh::hook_and_fork(&line).unwrap();
        eprintln!("neno's prompt hooks take {hook:?} per prompt, a fork {fork:?}");
        assert!(
            hook < fork,
            "{hook:?} per prompt, a fork {fork:?}, with {rc}"
        );
        let (after, _) = sandbox.next_prompt(&session, before + 3000).0;
        assert!(after > before + 3000);
    }
}

#[test]
fn only_the_session_s_own_shell_reports_prompts() {
    let Some(zsh) = zsh() else { return };
    let sandbox = zsh_sandbox(&zsh);
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let ((prompts, _), _) = sandbox.next_prompt(&session, 0);

    // Prompt marks and a directory written to the terminal, as a program
    // or a remote shell with another terminal's integration would.
    attacher.type_bytes(
        b"printf '\\033]133;A\\007\\033]133;D;7\\007\\033]7;file:///tmp\\007'; (exit 6)\n",
    );
    let ((prompts, status), cwd) = sandbox.next_prompt(&session, prompts);
    assert_eq!(status, 6);
    assert_eq!(cwd, sandbox.home.to_str().unwrap());

    // A shell started in the Session neither reports nor complains.
    let nested = format!("{} -i\n", zsh.display());
    attacher.type_bytes(nested.as_bytes());
    attacher.type_bytes(b"cd /tmp; (exit 5)\n");
    attacher.type_bytes(b"echo \"inner $+functions[__neno_precmd]\"; exit\n");
    attacher.wait_for_line("the inner shell's output", |line| line == "inner 0");
    let ((after, status), cwd) = sandbox.next_prompt(&session, prompts);
    assert_eq!((after, status), (prompts + 1, 0));
    assert_eq!(cwd, sandbox.home.to_str().unwrap());
    let screen = attacher.screen();
    assert!(!screen.contains("not found"), "{screen}");
}

#[test]
fn a_user_zshenv_that_fails_still_gets_neno_s_hooks() {
    let Some(zsh) = zsh() else { return };
    let sandbox = zsh_sandbox(&zsh);
    write(&sandbox.home.join(".zshenv"), "before=yes\nif [[ ; then\n");
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    attacher.shell_pid();
    let ((_, _), _) = sandbox.next_prompt(&session, 0);
    attacher.type_bytes(b"echo \"before=$before\"\n");
    attacher.wait_for_line("the shell's state", |line| line == "before=yes");
}
