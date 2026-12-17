//! The Session's login shell: which program, with which environment, and how
//! it becomes the PTY's session leader.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::AtomicBool;

use crate::record::SessionId;
use crate::release::ReleaseIdentity;

/// The `PATH` a Session's shell starts with. Login profiles usually extend it.
pub const DEFAULT_PATH: &str = "/usr/local/bin:/usr/bin:/bin:/usr/local/sbin:/usr/sbin:/sbin";

/// The shell to start and the environment to start it in.
#[derive(Debug)]
pub struct LoginShell {
    /// The shell program (`$SHELL`).
    pub path: PathBuf,
    /// Its arguments after `argv[0]` (none for a plain login shell).
    pub args: Vec<OsString>,
    /// Its whole environment.
    pub env: Vec<(String, OsString)>,
    /// Where it starts: the home directory, or `/` if that is missing.
    pub cwd: PathBuf,
    /// The user's home directory (`HOME`).
    pub home: PathBuf,
}

impl LoginShell {
    /// The user's login shell, from `$SHELL` (then `/etc/passwd`, then
    /// `/bin/sh`), with a scrubbed environment: nothing is inherited except
    /// who the user is. Like a fresh `ssh host`, without stale SSH variables
    /// or the Client's locale.
    pub fn for_session(session: &SessionId) -> io::Result<LoginShell> {
        let uid = rustix::process::getuid().as_raw();
        let passwd = passwd_entry(uid);
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .or_else(|| passwd.as_ref().map(|p| p.home.clone()))
            .ok_or_else(|| io::Error::other("HOME is not set"))?;
        let user = env::var_os("USER")
            .or_else(|| env::var_os("LOGNAME"))
            .or_else(|| passwd.as_ref().map(|p| p.name.clone().into()))
            .unwrap_or_else(|| uid.to_string().into());
        let path = env::var_os("SHELL")
            .map(PathBuf::from)
            .filter(|shell| shell.is_absolute())
            .or_else(|| passwd.as_ref().map(|p| p.shell.clone()))
            .filter(|shell| shell.is_absolute())
            .unwrap_or_else(|| PathBuf::from("/bin/sh"));
        let release = ReleaseIdentity::current();
        let env = vec![
            ("HOME".to_owned(), home.clone().into_os_string()),
            ("USER".to_owned(), user.clone()),
            ("LOGNAME".to_owned(), user),
            ("SHELL".to_owned(), path.clone().into_os_string()),
            ("PATH".to_owned(), DEFAULT_PATH.into()),
            ("TERM".to_owned(), "xterm-256color".into()),
            ("COLORTERM".to_owned(), "truecolor".into()),
            ("LANG".to_owned(), "C.UTF-8".into()),
            ("NENO_SESSION_ID".to_owned(), session.as_str().into()),
            ("NENO_RELEASE_ID".to_owned(), release.release_id.into()),
        ];
        let cwd = if home.is_dir() {
            home.clone()
        } else {
            PathBuf::from("/")
        };
        Ok(LoginShell {
            path,
            args: Vec::new(),
            env,
            cwd,
            home,
        })
    }
}

struct Passwd {
    name: String,
    home: PathBuf,
    shell: PathBuf,
}

/// This user's `/etc/passwd` line. neno-server is static, so there is no
/// NSS; sshd normally provides `HOME`, `USER` and `SHELL` anyway.
fn passwd_entry(uid: u32) -> Option<Passwd> {
    let passwd = fs::read_to_string("/etc/passwd").ok()?;
    passwd.lines().find_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        match fields.as_slice() {
            [name, _, entry_uid, _, _, home, shell, ..] if entry_uid.parse() == Ok(uid) => {
                Some(Passwd {
                    name: (*name).to_owned(),
                    home: PathBuf::from(home),
                    shell: PathBuf::from(shell),
                })
            }
            _ => None,
        }
    })
}

/// `neno-server exec-shell <shell> [ARGS]...`: the worker starts this on the
/// PTY's slave side. It becomes a new session leader with the PTY as its
/// controlling terminal, then replaces itself with `<shell> ARGS` as a login
/// shell (`argv[0]` = `-<name>`), keeping the environment it was given.
/// If that fails it starts a plain `/bin/sh` login shell, without the
/// arguments and without `ENV` or `ZDOTDIR`, which only made sense to
/// `<shell>`.
///
/// This step exists because only the child can make itself a session leader
/// and take a controlling terminal, and std's `pre_exec` hook is `unsafe`.
/// It also undoes signals ignored by whoever created the Session (`nohup`,
/// say), which would otherwise survive `exec` into every program in it.
pub fn exec_login_shell(shell: &Path, args: &[OsString]) -> ExitCode {
    reset_signal_dispositions();
    if let Err(error) = rustix::process::setsid() {
        eprintln!("neno: cannot start a new session: {error}");
    }
    if let Err(error) = rustix::process::ioctl_tiocsctty(io::stdin()) {
        eprintln!("neno: cannot take the terminal: {error}");
    }
    let error = login_command(shell).args(args).exec();
    eprintln!(
        "neno: cannot start {}: {error}; starting /bin/sh instead",
        shell.display()
    );
    let error = login_command(Path::new("/bin/sh"))
        .env_remove("ENV")
        .env_remove("ZDOTDIR")
        .exec();
    eprintln!("neno: cannot start /bin/sh: {error}");
    ExitCode::from(127)
}

/// `exec` resets every caught signal to its default action but keeps
/// ignored ones ignored. So catch every signal that can be caught: after
/// `exec`, none is ignored. (std's `exec` also resets SIGPIPE and the signal
/// mask.) The C library refuses the real-time signals it reserves for itself,
/// which it handles on its own.
fn reset_signal_dispositions() {
    static CAUGHT: AtomicBool = AtomicBool::new(false);
    for signal in 1..=64 {
        if !signal_hook::consts::FORBIDDEN.contains(&signal) {
            let _ = signal_hook::flag::register(signal, &CAUGHT);
        }
    }
}

fn login_command(shell: &Path) -> Command {
    let name = shell
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "sh".to_owned());
    let mut command = Command::new(shell);
    command.arg0(format!("-{name}"));
    command
}
