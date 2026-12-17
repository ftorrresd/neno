//! bash shell integration: a Session's bash starts as `-bash --posix` with
//! `ENV` pointing at neno's script, which reads the user's login files as
//! bash would and then installs neno's prompt hook. At each prompt the hook
//! tells the worker, over a private channel, where the shell is and how the
//! last command ended, and hands the command over for the Session's own
//! history and the user's history file. The user's files are never edited.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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

/// The same bash under another name: a plain login shell to neno.
fn plain_bash(sandbox: &Sandbox) -> PathBuf {
    let path = sandbox.root.join("plain/bash-plain");
    if !path.exists() {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("/bin/bash", &path).unwrap();
    }
    path
}

/// Types the same lines into neno's bash and into a plain login bash, both
/// started with `profile` as `~/.bash_profile`, and checks that both
/// screens end up the same: neno's hook shows nothing and changes nothing
/// the prompt or the user's hooks see. Each line is typed `pause` after its
/// prompt appeared. Returns neno's screen and its raw output.
fn same_screen_as_plain_bash(profile: &str, lines: &[&str], pause: Duration) -> (String, Vec<u8>) {
    let sandbox = Sandbox::new();
    // The shells wait until both are attached, so the screens show
    // everything from the first prompt on.
    write(
        &sandbox.home.join(".bash_profile"),
        &format!("until [ -e ~/.go ]; do sleep 0.05; done\n{profile}"),
    );
    let plain_shell = plain_bash(&sandbox);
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
        // One line per prompt, so the terminal never echoes type-ahead.
        for (typed, line) in lines.iter().chain(&["echo done-$((6 * 7))"]).enumerate() {
            common::wait_for("a prompt", || {
                (prompts_drawn(&attacher.screen()) > typed).then_some(())
            });
            std::thread::sleep(pause);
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
            "neno's bash shows\n{neno_screen}\nwhere plain bash shows\n{plain_screen}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// How many prompts (ending in `$`) a screen shows.
fn prompts_drawn(screen: &str) -> usize {
    screen
        .lines()
        .filter(|line| line.contains("$ ") || line.ends_with('$'))
        .count()
}

/// Whether neno wrote any of the in-band marks other terminals' shell
/// integrations use (OSC 133 prompt marks, OSC 7 directories).
fn has_in_band_marks(output: &[u8]) -> bool {
    output
        .windows(6)
        .any(|w| w == b"\x1b]133;" || w.starts_with(b"\x1b]7;"))
}

#[test]
fn a_plain_prompt_and_its_hooks_see_the_exit_status_as_without_neno() {
    let (screen, output) = same_screen_as_plain_bash(
        "PS1='[$? ${PIPESTATUS[*]}|$hook_saw] $ '\n\
         user_hook() { hook_saw=$?; }\n\
         PROMPT_COMMAND=user_hook\n",
        &["(exit 3)", "", "true | (exit 4)", "false", "true"],
        Duration::ZERO,
    );
    assert!(
        screen.contains("[3 3|3] $\n[3 3|3] $ true | (exit 4)\n[4 0 4|4] $ false\n[1 1|1] $ true"),
        "{screen}"
    );
    assert!(!has_in_band_marks(&output));
}

#[test]
fn an_array_prompt_command_keeps_every_status_for_each_hook() {
    let (screen, _) = same_screen_as_plain_bash(
        "PS1='[$hook_saw] $ '\n\
         first() { first_saw=\"$? ${PIPESTATUS[*]}\"; }\n\
         second() { hook_saw=\"$first_saw/$? ${PIPESTATUS[*]}\"; }\n\
         PROMPT_COMMAND=(first second)\n",
        &["true | (exit 4)"],
        Duration::ZERO,
    );
    assert!(screen.contains("[4 0 4/4 0 4] $ echo done"), "{screen}");
}

/// A prompt set up the way Starship's bash init does it, to check neno's
/// hook gets along with one: PROMPT_COMMAND is wrapped between a function
/// that saves `$?` and one that draws the prompt, and a DEBUG trap (what
/// Starship uses on bash before 4.4) starts the timer for the next command
/// once the prompt is drawn. A hook that ran after the prompt is drawn would
/// start it, and the user's time at the prompt would count. (bash 5+)
const STARSHIP_LIKE: &str = r#"PS1='$ '
PROMPT_COMMAND='old_hook=ran'
fx_ready= fx_started=
fx_preexec() {
    if [[ $fx_ready == true ]]; then fx_ready=false; fx_started=${EPOCHREALTIME/[.,]/}; fi
}
fx_set_status() { return "$1"; }
fx_pre() { fx_status=$?; fx_set_status "$fx_status"; }
fx_post() {
    fx_took=quick
    if [[ -n $fx_started ]] && ((${EPOCHREALTIME/[.,]/} - fx_started > 300000)); then
        fx_took=slow
    fi
    fx_started=
    PS1="[$fx_status $old_hook $fx_took] \$ "
    fx_ready=true
}
PROMPT_COMMAND=$'fx_pre\n'"$PROMPT_COMMAND"$'\nfx_post'
trap 'fx_preexec' DEBUG
"#;

#[test]
fn a_starship_like_prompt_works_as_without_neno() {
    let (screen, _) = same_screen_as_plain_bash(
        STARSHIP_LIKE,
        &["(exit 3)", "", "true"],
        Duration::from_millis(500),
    );
    assert!(
        screen.contains("[3 ran quick] $\n[3 ran quick] $ true\n[0 ran quick] $"),
        "{screen}"
    );
}

/// The real Starship, when `NENO_STARSHIP` names its binary: the tests
/// don't download it.
#[test]
fn starship_works_as_without_neno() {
    let Some(starship) = std::env::var_os("NENO_STARSHIP") else {
        eprintln!("skipped: set NENO_STARSHIP to a starship binary to run this test");
        return;
    };
    let starship = fs::canonicalize(starship).unwrap();
    let profile = format!(
        r#"PS1='$ '
export STARSHIP_CONFIG="$HOME/starship.toml"
cat >"$STARSHIP_CONFIG" <<'TOML'
add_newline = false
format = '$status\$ '
[status]
disabled = false
format = '$status '
TOML
eval "$('{}' init bash)"
"#,
        starship.display()
    );
    let (screen, _) = same_screen_as_plain_bash(
        &profile,
        &["(exit 3)", "", "true | (exit 4)", "true"],
        Duration::from_millis(100),
    );
    assert!(
        screen.contains("3 $\n3 $ true | (exit 4)\n4 $ true\n$"),
        "{screen}"
    );
}

#[test]
fn the_prompt_hook_costs_little() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let (before, _) = next_prompt(&sandbox, &session, 0).0;

    // The hook as PROMPT_COMMAND runs it, a thousand times; each run reports
    // a prompt. `time` is bash's own, so nothing forks but the hook would.
    attacher.type_bytes(
        b"TIMEFORMAT=%R; time for ((i = 0; i < 1000; i++)); do ${__neno_hook-}; done\n",
    );
    let seconds: f64 = attacher
        .wait_for_line("the time taken", |line| line.parse::<f64>().is_ok())
        .parse()
        .unwrap();
    let per_prompt = Duration::from_secs_f64(seconds / 1000.0);
    eprintln!("neno's prompt hook takes {per_prompt:?} per prompt");
    // About 60 µs here with a debug worker; one fork alone costs bash
    // about 450 µs.
    assert!(
        per_prompt < Duration::from_micros(250),
        "{per_prompt:?} per prompt"
    );
    let (after, _) = next_prompt(&sandbox, &session, before + 1000).0;
    assert!(after > before + 1000);
}

#[test]
fn only_the_session_s_own_shell_reports_prompts() {
    let sandbox = Sandbox::new();
    // Exported, so shells started inside the Session inherit it.
    write(
        &sandbox.home.join(".bash_profile"),
        "PS1='$ '\nexport PROMPT_COMMAND='inherited=yes'\n",
    );
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let ((prompts, _), _) = next_prompt(&sandbox, &session, 0);

    // Prompt marks and a directory written to the terminal, as a program
    // or a remote shell with another terminal's integration would.
    attacher.type_bytes(
        b"printf '\\033]133;A\\007\\033]133;D;7\\007\\033]7;file:///tmp\\007'; (exit 6)\n",
    );
    let ((prompts, status), cwd) = next_prompt(&sandbox, &session, prompts);
    assert_eq!(status, 6);
    assert_eq!(cwd, sandbox.home.to_str().unwrap());

    // A shell started in the Session neither reports nor complains.
    attacher.type_bytes(b"bash --norc -i\n");
    attacher.wait_for_line("the inner shell", |line| line.starts_with("bash-"));
    attacher.type_bytes(b"cd /tmp; (exit 5)\n");
    attacher.type_bytes(b"echo \"inner $inherited\"; exit\n");
    attacher.wait_for_line("the inner shell's output", |line| line == "inner yes");
    let ((after, status), cwd) = next_prompt(&sandbox, &session, prompts);
    assert_eq!((after, status), (prompts + 1, 0));
    assert_eq!(cwd, sandbox.home.to_str().unwrap());
    let screen = attacher.screen();
    assert!(!screen.contains("not found"), "{screen}");
}

#[test]
fn bash_reads_the_logout_file_when_the_session_s_shell_exits() {
    let sandbox = Sandbox::new();
    write(
        &sandbox.home.join(".bash_logout"),
        "echo bye >~/logged-out\n",
    );
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    attacher.shell_pid();
    attacher.type_bytes(b"exit\n");
    attacher.wait();
    assert_eq!(
        fs::read_to_string(sandbox.home.join("logged-out")).unwrap(),
        "bye\n"
    );
}
