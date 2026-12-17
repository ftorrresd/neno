//! bash shell integration: a Session's bash starts as `-bash --posix` with
//! `ENV` pointing at neno's script, which reads the user's login files as
//! bash would and then installs neno's prompt hook. At each prompt the hook
//! tells the worker, over a private channel, where the shell is and how the
//! last command ended, and hands the command over for the Session's own
//! history and the user's history file. The user's files are never edited.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::Sandbox;

/// The directories of this sandbox's Sessions.
fn session_dir(sandbox: &Sandbox, session: &str) -> PathBuf {
    let machines = sandbox.state_home.join("neno/machines");
    let machine = fs::read_dir(&machines)
        .unwrap()
        .next()
        .expect("a machine directory")
        .unwrap()
        .path();
    machine.join("sessions").join(session)
}

/// A NUL-separated `/proc/<pid>/<file>`, as a list.
fn proc_list(pid: u32, file: &str) -> Vec<String> {
    let bytes = fs::read(format!("/proc/{pid}/{file}")).unwrap();
    bytes
        .split(|&b| b == 0)
        .filter(|item| !item.is_empty())
        .map(|item| String::from_utf8_lossy(item).into_owned())
        .collect()
}

fn write(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
}

#[test]
fn bash_starts_in_posix_mode_with_neno_s_script_and_reads_the_login_files() {
    let sandbox = Sandbox::new();
    write(
        &sandbox.home.join(".bash_profile"),
        "PS1='$ '\nunset PROMPT_COMMAND\nread_by_login=bash_profile\n",
    );
    // bash reads only the first of these that exists.
    write(&sandbox.home.join(".profile"), "read_by_login=profile\n");
    // A login shell doesn't read .bashrc unless the profile says so.
    write(&sandbox.home.join(".bashrc"), "read_bashrc=yes\n");
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let shell = attacher.shell_pid();

    assert_eq!(proc_list(shell, "cmdline"), ["-bash", "--posix"]);
    let env = proc_list(shell, "environ");
    let script = env
        .iter()
        .find_map(|var| var.strip_prefix("ENV="))
        .expect("bash starts with ENV set");
    assert!(
        Path::new(script).starts_with(session_dir(&sandbox, &session)),
        "ENV={script} is not in the Session's private directory"
    );

    attacher.type_bytes(
        b"echo \"posix=$(shopt -qo posix && echo on || echo off) \
          login=$(shopt -q login_shell && echo yes || echo no) \
          env=${ENV-unset} pc=${POSIXLY_CORRECT-unset} \
          profile=$read_by_login rc=${read_bashrc-unread}\"\n",
    );
    attacher.wait_for_line("the shell's startup state", |line| {
        line == "posix=off login=yes env=unset pc=unset profile=bash_profile rc=unread"
    });
}

/// What `bash` holds after start-up: variables, functions, aliases,
/// options, traps and umask, one entry per item, from the dump that
/// [`DUMP_STATE`] wrote.
fn shell_state(dump: &str) -> Vec<String> {
    let mut entries: Vec<String> = Vec::new();
    for line in dump.lines() {
        let starts_entry = ["declare ", "alias ", "trap ", "flags=", "umask=", "shopt "]
            .iter()
            .any(|prefix| line.starts_with(prefix))
            || entries.is_empty();
        if starts_entry {
            entries.push(line.to_owned());
        } else {
            // A value that spans lines.
            let last = entries.last_mut().unwrap();
            last.push('\n');
            last.push_str(line);
        }
    }
    entries
}

/// The variable or function an entry of [`shell_state`] is about.
fn entry_name(entry: &str) -> Option<&str> {
    let rest = entry.strip_prefix("declare ")?;
    let rest = rest.split_once(' ')?.1;
    Some(rest.split(['=', ' ', '\n']).next().unwrap_or(rest))
}

/// Dumps a shell's state to `~/state-$1`, renamed into place when done.
const DUMP_STATE: &str = "{ declare -p; declare -F; alias; \
    shopt | sed 's/^/shopt /'; set -o | sed 's/^/shopt -o /'; trap -p; \
    echo \"flags=$-\"; echo \"umask=$(umask)\"; } >~/.state 2>&1; mv ~/.state ~/state-";

/// Variables that differ between any two shells, or that only say which
/// program runs.
const DYNAMIC: &[&str] = &[
    "_",
    "BASH",
    "BASHPID",
    "BASH_ARGC",
    "BASH_ARGV",
    "BASH_ARGV0",
    "BASH_COMMAND",
    "BASH_LINENO",
    "BASH_SOURCE",
    "COLUMNS",
    "EPOCHREALTIME",
    "EPOCHSECONDS",
    "FUNCNAME",
    "HISTCMD",
    "LINENO",
    "LINES",
    "NENO_SESSION_ID",
    "OLDPWD",
    "PIPESTATUS",
    "PPID",
    "RANDOM",
    "SECONDS",
    "SHELL",
    "SRANDOM",
];

#[test]
fn bash_starts_up_like_a_plain_login_shell() {
    let sandbox = Sandbox::new();
    // Like many distributions' skeleton files: the profile reads .bashrc.
    write(
        &sandbox.home.join(".bash_profile"),
        "if [ -f ~/.bashrc ]; then . ~/.bashrc; fi\n\
         PATH=\"$HOME/bin:$PATH\"\n\
         export EDITOR=vi\n\
         shopt -s globstar\n",
    );
    write(
        &sandbox.home.join(".bashrc"),
        "PS1='$ '\n\
         unset PROMPT_COMMAND\n\
         HISTCONTROL=ignoreboth\n\
         declare -i counter=1\n\
         alias ll='ls -l'\n\
         greet() { echo hello; }\n\
         set -o noclobber\n",
    );
    // The same bash under another name is a plain login shell to neno.
    let plain_bash = sandbox.root.join("plain/bash-plain");
    fs::create_dir_all(plain_bash.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("/bin/bash", &plain_bash).unwrap();

    let neno = sandbox.create_session();
    let plain = sandbox.create_session_with(|command| {
        command.env("SHELL", &plain_bash);
    });
    for (session, name) in [(&neno, "neno"), (&plain, "plain")] {
        let mut attacher = sandbox.attach(session);
        attacher.shell_pid();
        attacher.type_bytes(format!("{DUMP_STATE}{name}\n").as_bytes());
        common::wait_for("the shell's state", || {
            sandbox
                .home
                .join(format!("state-{name}"))
                .exists()
                .then_some(())
        });
    }
    let read = |name: &str| fs::read_to_string(sandbox.home.join(format!("state-{name}"))).unwrap();
    let (neno_dump, plain_dump) = (read("neno"), read("plain"));
    let neno_state = shell_state(&neno_dump);
    let plain_state = shell_state(&plain_dump);
    let comparable = |state: &[String]| -> Vec<String> {
        state
            .iter()
            .filter(|entry| match entry_name(entry) {
                Some(name) => {
                    !DYNAMIC.contains(&name)
                        && !name.starts_with("__neno")
                        && name != "neno"
                        && name != "PROMPT_COMMAND"
                }
                None => true,
            })
            .cloned()
            .collect()
    };
    let neno_only: Vec<String> = comparable(&neno_state)
        .into_iter()
        .filter(|entry| !plain_state.contains(entry))
        .collect();
    let plain_only: Vec<String> = comparable(&plain_state)
        .into_iter()
        .filter(|entry| !neno_state.contains(entry))
        .collect();
    assert!(
        neno_only.is_empty() && plain_only.is_empty(),
        "neno's bash differs from a plain login bash:\nonly in neno's: {neno_only:#?}\n\
         only in the plain one: {plain_only:#?}"
    );
    // The files were read at all.
    assert!(neno_state.iter().any(|entry| entry == "alias ll='ls -l'"));
    assert!(
        neno_state
            .iter()
            .any(|entry| entry.starts_with("declare -x EDITOR=\"vi\""))
    );
    assert!(
        neno_state
            .iter()
            .any(|entry| entry.starts_with("declare -x PATH=\"")
                && entry.contains(&format!("{}/bin:", sandbox.home.display())))
    );
}

/// What `session list` knows about the Session's prompt: the number of
/// prompts reported so far, and the exit status the last one reported.
fn prompt_report(sandbox: &Sandbox, session: &str) -> Option<(u64, i64)> {
    let listed = sandbox.listed(session)?;
    let prompt = &listed["prompt"];
    Some((prompt["prompts"].as_u64()?, prompt["exit_status"].as_i64()?))
}

/// Waits until the Session has reported more than `after` prompts, and
/// returns the latest report and the Session's listed directory.
fn next_prompt(sandbox: &Sandbox, session: &str, after: u64) -> ((u64, i64), String) {
    common::wait_for("a prompt report", || {
        let report = prompt_report(sandbox, session).filter(|&(prompts, _)| prompts > after)?;
        let cwd = sandbox.listed(session)?["cwd"].as_str()?.to_owned();
        Some((report, cwd))
    })
}

#[test]
fn each_prompt_tells_the_worker_how_the_last_command_ended_and_where_the_shell_is() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    attacher.shell_pid();
    let (first, _) = next_prompt(&sandbox, &session, 0);
    assert_eq!(sandbox.listed(&session).unwrap()["prompt"]["shell"], "bash");

    // The directory as the shell names it, through a symbolic link.
    fs::create_dir(sandbox.home.join("real")).unwrap();
    std::os::unix::fs::symlink("real", sandbox.home.join("link")).unwrap();
    attacher.type_bytes(b"cd ~/link && (exit 3)\n");
    let ((prompts, status), cwd) = next_prompt(&sandbox, &session, first.0);
    assert_eq!(status, 3);
    assert_eq!(cwd, sandbox.home.join("link").to_str().unwrap());

    // An empty command line is a prompt too; it keeps the status.
    attacher.type_bytes(b"\n");
    let ((again, status), _) = next_prompt(&sandbox, &session, prompts);
    assert_eq!((again, status), (prompts + 1, 3));
    attacher.type_bytes(b"true\n");
    let ((_, status), _) = next_prompt(&sandbox, &session, again);
    assert_eq!(status, 0);
}

/// Types each command and waits for the prompt that follows it.
fn run_commands(
    sandbox: &Sandbox,
    session: &str,
    attacher: &mut common::Attacher,
    commands: &[&str],
) {
    let (mut prompts, _) = next_prompt(sandbox, session, 0).0;
    for command in commands {
        attacher.type_bytes(format!("{command}\n").as_bytes());
        prompts = next_prompt(sandbox, session, prompts).0.0;
    }
}

#[test]
fn each_command_goes_to_the_session_s_history_and_the_user_s_history_file() {
    let sandbox = Sandbox::new();
    write(
        &sandbox.home.join(".bash_profile"),
        "PS1='$ '\nunset PROMPT_COMMAND\n\
         HISTCONTROL=ignorespace:ignoredups\nHISTIGNORE='ls:secret *'\n",
    );
    write(&sandbox.home.join(".bash_history"), "from before\n");
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);

    run_commands(
        &sandbox,
        &session,
        &mut attacher,
        &[
            "echo one",
            " echo hidden",
            "echo one",
            "ls",
            "secret stuff",
            "for i in 1 2; do\necho $i\ndone",
            "echo two",
        ],
    );

    let session_history = session_dir(&sandbox, &session).join("shell/bash_history");
    let wanted = "echo one\nfor i in 1 2; do echo $i; done\necho two\n";
    assert_eq!(fs::read_to_string(&session_history).unwrap(), wanted);
    // The user's file has them while the Session runs, after what it had.
    assert_eq!(
        fs::read_to_string(sandbox.home.join(".bash_history")).unwrap(),
        format!("from before\n{wanted}")
    );
}

#[test]
fn history_keeps_timestamps_and_a_profile_that_appends_history_itself() {
    let sandbox = Sandbox::new();
    // A common way to share history between terminals.
    write(
        &sandbox.home.join(".bash_profile"),
        "PS1='$ '\nPROMPT_COMMAND='history -a; history -n'\n\
         HISTTIMEFORMAT='%F %T '\nHISTFILE=~/.my_history\n",
    );
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);

    run_commands(&sandbox, &session, &mut attacher, &["echo one", "echo two"]);

    let history = fs::read_to_string(sandbox.home.join(".my_history")).unwrap();
    let commands: Vec<&str> = history
        .lines()
        .filter(|line| !line.starts_with('#'))
        .collect();
    assert_eq!(commands, ["echo one", "echo two"], "{history}");
    let stamps = history
        .lines()
        .filter(|line| line.len() > 1 && line[1..].bytes().all(|b| b.is_ascii_digit()))
        .count();
    assert_eq!(stamps, 2, "{history}");
    assert!(!sandbox.home.join(".bash_history").exists());
}

#[test]
fn the_session_s_own_history_is_deleted_when_the_session_ends() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    run_commands(&sandbox, &session, &mut attacher, &["echo kept"]);
    let session_history = session_dir(&sandbox, &session).join("shell/bash_history");
    assert_eq!(fs::read_to_string(&session_history).unwrap(), "echo kept\n");

    attacher.type_bytes(b"exit\n");
    attacher.wait();

    assert!(!session_history.exists());
    // The user's history file keeps the Session's commands, and bash adds
    // the last one on its way out, as it always does.
    assert_eq!(
        fs::read_to_string(sandbox.home.join(".bash_history")).unwrap(),
        "echo kept\nexit\n"
    );
}

#[test]
fn sessions_have_a_neno_command_and_path_is_left_alone() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let shell = attacher.shell_pid();
    let release = proc_list(shell, "environ")
        .into_iter()
        .find_map(|var| var.strip_prefix("NENO_RELEASE_ID=").map(str::to_owned))
        .unwrap();

    attacher.type_bytes(b"echo \"neno is a $(type -t neno)\"\n");
    attacher.wait_for_line("neno's type", |line| line == "neno is a function");
    attacher.type_bytes(b"neno version | grep release-id\n");
    attacher.wait_for_line("the Release", |line| {
        line == format!("release-id: {release}")
    });
    attacher.type_bytes(b"neno no-such-thing 2>/dev/null; echo \"status=$?\"\n");
    attacher.wait_for_line("an unknown command's status", |line| line == "status=2");
    attacher.type_bytes(b"neno | head -1\n");
    attacher.wait_for_line("the usage", |line| {
        line.starts_with("neno's commands inside a Session")
    });

    // PATH is what the login files made it (the plain-shell comparison
    // checks it against bash without neno).
    attacher.type_bytes(b"echo \"path=$PATH\"\n");
    let path = attacher.wait_for_line("PATH", |line| line.starts_with("path="));
    assert!(!path.contains("neno"), "{path}");
}
