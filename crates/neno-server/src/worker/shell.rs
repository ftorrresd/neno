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

use neno_proto::environment::is_nenos_own;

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
    /// or the Client's locale. A Local Host Session then adopts its
    /// Client's environment ([`LoginShell::adopt`]).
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

    /// Starts the shell from `client`'s environment, a Local Host
    /// Client's (ADR 0019), under the variables the worker sets:
    ///
    /// 1. Every one of neno's own (`TERM`, `COLORTERM`, `NENO_*`;
    ///    [`neno_proto::environment::is_nenos_own`]) and who the user is
    ///    (`HOME`, `USER`, `LOGNAME`, `SHELL`) are the worker's: a Client's
    ///    are dropped.
    /// 2. `PWD`, `OLDPWD`, `SHLVL` and `_` describe the Client's own
    ///    process: they are dropped, and the shell sets its own.
    /// 3. `PATH` and `LANG` are only defaults: a Client's replace them.
    /// 4. Everything else of the Client's is kept.
    ///
    /// What the worker adds later wins over all of these: the shell
    /// integration's variables ([`LoginShell::inject`]) and a Recovered
    /// shell's `PWD`. An empty `client` changes nothing.
    pub fn adopt(&mut self, client: impl IntoIterator<Item = (OsString, OsString)>) {
        let mut env: Vec<(String, OsString)> = Vec::new();
        for (name, value) in client {
            // A name a shell can be given is text in practice; one that
            // isn't is left out.
            let Ok(name) = name.into_string() else {
                continue;
            };
            let dropped = is_nenos_own(name.as_bytes())
                || matches!(
                    name.as_str(),
                    "HOME" | "USER" | "LOGNAME" | "SHELL" | "PWD" | "OLDPWD" | "SHLVL" | "_"
                );
            if !dropped && !env.iter().any(|(existing, _)| *existing == name) {
                env.push((name, value));
            }
        }
        if env.is_empty() {
            return;
        }
        for (name, value) in std::mem::take(&mut self.env) {
            let default = matches!(name.as_str(), "PATH" | "LANG");
            if let Some(at) = env.iter().position(|(existing, _)| *existing == name) {
                if default {
                    continue;
                }
                env.remove(at);
            }
            env.push((name, value));
        }
        self.env = env;
    }

    /// Adds the shell integration's variables, which win over any the
    /// shell had. A Client's `ZDOTDIR` that zsh's integration takes the
    /// place of goes to the shell as `NENO_ZDOTDIR`, and the integration
    /// gives it back.
    pub fn inject(&mut self, variables: Vec<(String, OsString)>) {
        for (name, value) in variables {
            if let Some(at) = self.env.iter().position(|(existing, _)| *existing == name) {
                let (_, theirs) = self.env.remove(at);
                if name == "ZDOTDIR" {
                    self.env.push((USER_ZDOTDIR.to_owned(), theirs));
                }
            }
            self.env.push((name, value));
        }
    }
}

/// Where zsh's integration finds the `ZDOTDIR` the shell would have had.
pub const USER_ZDOTDIR: &str = "NENO_ZDOTDIR";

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
