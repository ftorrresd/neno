//! Reaching a Host through the user's own `ssh` (ADR 0018): one run per
//! Host, whose remote command is `neno-server mux --stdio`, carrying every
//! channel ([`crate::mux`]).
//!
//! **The command line** is `ssh -T [-l USER] [-p PORT] [-i IDENTITY] --
//! ADDRESS COMMAND` ([`SystemSsh::arguments`]): `-T` because no terminal
//! is wanted, then only the settings of the Host's entry in neno's config,
//! so the user's ssh_config applies in full (`ProxyCommand`, `ProxyJump`,
//! `ControlMaster`, agents, `known_hosts`). An identity file that isn't
//! absolute is in the home directory, written `~/…`, which `ssh` expands.
//!
//! **The remote command** is the Client's own Release's mux, in the
//! install directory the Host's environment names
//! (`${XDG_DATA_HOME:-~/.local/share}/neno`, with an XDG_DATA_HOME that
//! isn't absolute ignored), run by `sh` so that every login shell reads it
//! the same way. The Release must already be installed there; installing
//! inside the one login is a bootstrap's job (a later step).
//!
//! **The process** runs with neno's own environment, without a controlling
//! terminal: through util-linux's `setsid`, which makes it the leader of a
//! session of its own (std can't call `setsid(2)` in the child without
//! `unsafe`), so it can't open `/dev/tty` and ask there. Its stdin and
//! stdout are the mux's stream; its stderr is read all along and its last
//! lines ([`STDERR_LINES`]) kept, so that when it fails the user sees
//! `ssh`'s own message ([`SystemSshError::Exited`]).
//!
//! Until the built-in SSH client is removed, a Connection uses this only
//! when `NENO_SYSTEM_SSH=1` ([`SystemSsh::from_env`]).

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::ChildStderr;
use tokio::sync::{Notify, oneshot};

use crate::channel::Command;
use crate::config::Host;
use crate::mux::{MuxChannels, MuxError};

/// How many of `ssh`'s last stderr lines a failure shows.
pub const STDERR_LINES: usize = 10;

/// The longest stderr line kept, in bytes.
const LINE_LIMIT: usize = 1024;

/// How long a failed `ssh` gets to exit and finish its stderr.
const EXIT_WAIT: Duration = Duration::from_secs(5);

/// How long `ssh` gets to start the mux by default: generous, for a slow
/// ProxyCommand, a jump host or a login that asks something. Ticket 06
/// (system-ssh) may tie it to ssh's own `ConnectTimeout`.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(30);

/// The environment variable that turns this path on: `NENO_SYSTEM_SSH=1`.
pub const SYSTEM_SSH_VAR: &str = "NENO_SYSTEM_SSH";

/// How to run the user's `ssh`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemSsh {
    /// The `ssh` to run: a name looked up on `PATH`, or a path. Default:
    /// `ssh`.
    pub program: OsString,
    /// How long `ssh` gets to start the mux before the attempt fails.
    /// Default: [`HELLO_TIMEOUT`].
    pub hello_timeout: Duration,
}

impl Default for SystemSsh {
    fn default() -> SystemSsh {
        SystemSsh {
            program: "ssh".into(),
            hello_timeout: HELLO_TIMEOUT,
        }
    }
}

/// Why connecting through `ssh` failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SystemSshError {
    /// `ssh` couldn't be started.
    #[error("cannot run {program}: {error}")]
    Start {
        /// What was run.
        program: String,
        /// Why not.
        error: String,
    },
    /// util-linux's `setsid` isn't installed.
    #[error("neno runs ssh through util-linux's setsid, which isn't on PATH")]
    NoSetsid,
    /// `ssh` hadn't started the mux after `after`: it was ended.
    #[error("{}", timed_out_message(.after, .stderr))]
    TimedOut {
        /// How long it had.
        after: Duration,
        /// Its last stderr lines.
        stderr: String,
    },
    /// `ssh` ended (or its stream did) before neno-server's mux started:
    /// its last stderr lines, verbatim, say why.
    #[error("{}", exited_message(.status, .stderr, .mux))]
    Exited {
        /// Its exit status, if it exited.
        status: Option<i32>,
        /// Its last stderr lines.
        stderr: String,
        /// What was wrong with the stream, when `ssh` had nothing to say.
        mux: MuxError,
    },
}

fn timed_out_message(after: &Duration, stderr: &str) -> String {
    let message = format!(
        "ssh hadn't started neno-server mux after {} s",
        after.as_secs()
    );
    match stderr {
        "" => message,
        stderr => format!("{message}; ssh said:\n{stderr}"),
    }
}

fn exited_message(status: &Option<i32>, stderr: &str, mux: &MuxError) -> String {
    if !stderr.is_empty() {
        return stderr.to_owned();
    }
    match (status, mux) {
        (Some(status), MuxError::Ended) => {
            format!("ssh exited with status {status} before neno-server mux started")
        }
        (_, mux) => mux.to_string(),
    }
}

impl SystemSsh {
    /// The default `ssh` if `NENO_SYSTEM_SSH=1`, else `None` (the built-in
    /// client).
    pub fn from_env() -> Option<SystemSsh> {
        std::env::var_os(SYSTEM_SSH_VAR)
            .is_some_and(|value| value == "1")
            .then(SystemSsh::default)
    }

    /// `ssh`'s arguments for reaching `host` and running the mux of
    /// `release_id` there. See the [module docs](self).
    pub fn arguments(host: &Host, release_id: &str) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec!["-T".into()];
        if let Some(user) = &host.user {
            args.extend(["-l".into(), user.into()]);
        }
        if let Some(port) = host.port {
            args.extend(["-p".into(), port.to_string().into()]);
        }
        if let Some(file) = &host.identity_file {
            args.extend(["-i".into(), identity_file(file)]);
        }
        let destination = host.address.as_deref().unwrap_or(&host.name);
        args.extend(["--".into(), destination.into(), remote_command(release_id)]);
        args
    }

    /// Runs `ssh` for `host` and starts the mux of `release_id` there.
    /// Fails with `ssh`'s own message if it ends first.
    pub async fn connect(
        &self,
        host: &Host,
        release_id: &str,
    ) -> Result<MuxChannels, SystemSshError> {
        let args = SystemSsh::arguments(host, release_id);
        let mut child = spawn(SETSID.as_ref(), &self.program, &args)?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let tail = Tail::default();
        let stderr_done = tail.collect(child.stderr.take().expect("piped"));
        let kill = Arc::new(Notify::new());
        let killed = kill.clone();
        let (exited_tx, mut exited) = oneshot::channel();
        tokio::spawn(async move {
            // Ends the run when asked to, and reports how it ended.
            let status = tokio::select! {
                status = child.wait() => status.ok(),
                () = killed.notified() => {
                    let _ = child.start_kill();
                    child.wait().await.ok()
                }
            };
            let _ = exited_tx.send(status.and_then(|status| status.code()));
        });
        let shut_down = kill.clone();
        let on_shut_down = Box::new(move || shut_down.notify_one());
        let started = tokio::time::timeout(
            self.hello_timeout,
            MuxChannels::start(stdout, stdin, on_shut_down),
        )
        .await;
        match started {
            Ok(Ok(channels)) => Ok(channels),
            Err(_) => {
                kill.notify_one();
                let _ = exited.await;
                let _ = tokio::time::timeout(EXIT_WAIT, stderr_done).await;
                Err(SystemSshError::TimedOut {
                    after: self.hello_timeout,
                    stderr: tail.text(),
                })
            }
            Ok(Err(mux)) => {
                // Usually `ssh` has failed and is exiting: what it says
                // last is why. One that printed too much is ended.
                if mux == MuxError::Noise {
                    kill.notify_one();
                }
                let status = match tokio::time::timeout(EXIT_WAIT, &mut exited).await {
                    Ok(status) => status.ok().flatten(),
                    Err(_) => {
                        kill.notify_one();
                        exited.await.ok().flatten()
                    }
                };
                let _ = tokio::time::timeout(EXIT_WAIT, stderr_done).await;
                Err(SystemSshError::Exited {
                    status,
                    stderr: tail.text(),
                    mux,
                })
            }
        }
    }
}

/// `-i`'s value: absolute and `~` paths as written, others in `~`.
fn identity_file(file: &Path) -> OsString {
    if file.is_absolute() || file.starts_with("~") {
        file.as_os_str().to_owned()
    } else {
        let mut home: OsString = "~/".into();
        home.push(file.as_os_str());
        home
    }
}

/// The remote command: the mux of `release_id`, as one line every login
/// shell reads the same way.
fn remote_command(release_id: &str) -> OsString {
    let script = format!(
        "case \"$XDG_DATA_HOME\" in /*) d=\"$XDG_DATA_HOME\" ;; *) d=\"$HOME/.local/share\" ;; esac; \
         exec \"$d/neno/releases/{release_id}/neno-server\" mux --stdio"
    );
    Command::new("sh")
        .arg("-c")
        .arg(script)
        .shell_line()
        .expect("a Release ID needs no quoting")
        .into()
}

/// util-linux's `setsid`, which runs `ssh` in a session of its own.
const SETSID: &str = "setsid";

/// Starts `program` with `args` in a session of its own, through `setsid`.
fn spawn(
    setsid: &std::ffi::OsStr,
    program: &OsString,
    args: &[OsString],
) -> Result<tokio::process::Child, SystemSshError> {
    let started = tokio::process::Command::new(setsid)
        .arg(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    started.map_err(|error| match error.kind() {
        // `setsid` itself reports an `ssh` it can't find, on stderr.
        std::io::ErrorKind::NotFound => SystemSshError::NoSetsid,
        _ => SystemSshError::Start {
            program: format!("setsid {}", program.to_string_lossy()),
            error: error.to_string(),
        },
    })
}

/// The last lines of a stream.
#[derive(Clone, Default)]
struct Tail(Arc<Mutex<VecDeque<String>>>);

impl Tail {
    /// Keeps reading `stderr` in the background; the receiver hears when
    /// it has ended.
    fn collect(&self, stderr: ChildStderr) -> oneshot::Receiver<()> {
        let (done, ended) = oneshot::channel();
        let lines = self.0.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr);
            let mut line = Vec::new();
            loop {
                line.clear();
                match reader.read_until(b'\n', &mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let text = String::from_utf8_lossy(&line[..line.len().min(LINE_LIMIT)])
                    .trim_end_matches(['\n', '\r'])
                    .to_owned();
                let mut lines = lines.lock().unwrap_or_else(|e| e.into_inner());
                lines.push_back(text);
                while lines.len() > STDERR_LINES {
                    lines.pop_front();
                }
            }
            let _ = done.send(());
        });
        ended
    }

    fn text(&self) -> String {
        let lines = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut text = lines.iter().cloned().collect::<Vec<_>>().join("\n");
        text.truncate(text.trim_end().len());
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_missing_setsid_is_named() {
        let started = spawn("/nonexistent/setsid".as_ref(), &"ssh".into(), &[]);
        let error = started.expect_err("no setsid");
        assert_eq!(error, SystemSshError::NoSetsid);
        assert_eq!(
            error.to_string(),
            "neno runs ssh through util-linux's setsid, which isn't on PATH"
        );
    }
}
