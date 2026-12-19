//! Reaching a Host: running a command there on a channel of its own, with
//! its stdin and stdout as byte streams.
//!
//! Everything in the client core that talks to a Host (installing
//! `neno-server`, the bridge, Transfers, the Connection and its Releases)
//! does it through [`HostChannels`], never through an SSH client directly.
//! One value stands for one link to one Host: every channel opened through
//! it shares that link, and [`HostChannels::shut_down`] ends them all at
//! once, for a link that stopped answering.
//!
//! A [`Channel`] is the command's two directions: [`ChannelInput`] writes
//! to its stdin, and [`ChannelOutput`] reads what it does ([`ChannelEvent`]:
//! its stdout and stderr, how it ended) until the channel closes. The two
//! halves are independent, so a reader never waits for a writer.
//!
//! Implementations:
//!
//! - the built-in SSH client's connection ([`crate::ssh`]):
//!   one exec channel per command, which the remote account's login shell
//!   runs from the line [`Command::shell_line`] gives;
//! - [`LocalChannels`]: processes on this computer, run directly with an
//!   environment of their own, for tests and development.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::watch;
use tokio::time::Instant;

/// A boxed future, for the traits' async methods.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How long a local command gets to exit, and to close its stderr, once
/// its stdout has ended.
const EXIT_WAIT: Duration = Duration::from_secs(2);

/// A link to one Host that runs commands there, each on a channel of its
/// own. See the [module docs](self).
pub trait HostChannels: Send + Sync {
    /// Starts `command` on a new channel.
    fn open<'a>(&'a self, command: &'a Command) -> BoxFuture<'a, Result<Channel, ChannelError>>;

    /// Ends the link at once, without a word to the Host, and with it every
    /// channel on it.
    fn shut_down(&self);

    /// Whether the link has ended.
    fn is_closed(&self) -> bool;
}

/// A command running on a channel: its stdin and what it does.
pub struct Channel {
    /// Its stdin.
    pub input: Box<dyn ChannelInput>,
    /// Its stdout, its stderr and its end.
    pub output: Box<dyn ChannelOutput>,
}

impl fmt::Debug for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Channel").finish_non_exhaustive()
    }
}

/// The writing half of a [`Channel`]: the command's stdin.
pub trait ChannelInput: Send {
    /// Writes all of `data`.
    fn write<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), ChannelError>>;

    /// Ends the command's stdin, keeping the channel open for what it says
    /// as it exits.
    fn finish(&mut self) -> BoxFuture<'_, ()>;

    /// Ends the command's stdin and closes the channel.
    fn close(&mut self) -> BoxFuture<'_, ()>;
}

/// The reading half of a [`Channel`].
pub trait ChannelOutput: Send {
    /// What the command did next, or `None` once the channel has closed.
    /// Cancelling the call loses nothing.
    fn next(&mut self) -> BoxFuture<'_, Option<ChannelEvent>>;
}

/// Something a command on a channel did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelEvent {
    /// It wrote this to its stdout.
    Stdout(Vec<u8>),
    /// It wrote this to its stderr.
    Stderr(Vec<u8>),
    /// It exited with this status.
    Exited(u32),
    /// A signal ended it.
    Killed(String),
    /// The Host refused to run it; the channel closes.
    Refused,
}

/// Why a channel couldn't be opened or written to.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ChannelError(String);

impl ChannelError {
    /// An error saying `message`.
    pub fn new(message: impl Into<String>) -> ChannelError {
        ChannelError(message.into())
    }
}

/// A command to run on a Host: a program and its arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    program: OsString,
    args: Vec<OsString>,
}

impl Command {
    /// Runs `program`, with no arguments yet.
    pub fn new(program: impl Into<OsString>) -> Command {
        Command {
            program: program.into(),
            args: Vec::new(),
        }
    }

    /// Adds an argument.
    pub fn arg(mut self, arg: impl Into<OsString>) -> Command {
        self.args.push(arg.into());
        self
    }

    /// Adds arguments.
    pub fn args<I>(mut self, args: I) -> Command
    where
        I: IntoIterator,
        I::Item: Into<OsString>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// The program.
    pub fn program(&self) -> &OsStr {
        &self.program
    }

    /// The arguments.
    pub fn arguments(&self) -> &[OsString] {
        &self.args
    }

    /// The command as one line that every login shell (sh, bash, zsh, ksh,
    /// fish, csh) reads the same way: plain words as they are, anything
    /// else in single quotes. Fails for a word one of those shells treats
    /// specially even in single quotes.
    pub fn shell_line(&self) -> Result<String, ChannelError> {
        let words: Vec<String> = std::iter::once(&self.program)
            .chain(&self.args)
            .map(|word| quote(word))
            .collect::<Result<_, _>>()?;
        Ok(words.join(" "))
    }
}

fn quote(word: &OsStr) -> Result<String, ChannelError> {
    let refused = || ChannelError(format!("{word:?} can't be quoted for every shell"));
    let word = word.to_str().ok_or_else(refused)?;
    let plain = word
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b));
    if !word.is_empty() && plain {
        return Ok(word.to_owned());
    }
    if word.is_empty() || word.contains(['\'', '\\', '!', '\n', '\r']) {
        return Err(refused());
    }
    Ok(format!("'{word}'"))
}

/// Processes on this computer, each command run directly (no shell) with
/// exactly the environment given. [`HostChannels::shut_down`] kills every
/// process started through it; dropping it ends none.
pub struct LocalChannels {
    env: Vec<(OsString, OsString)>,
    shut_down: watch::Sender<bool>,
}

impl LocalChannels {
    /// Runs commands with exactly `env` as their environment.
    pub fn new(env: Vec<(OsString, OsString)>) -> LocalChannels {
        LocalChannels {
            env,
            shut_down: watch::Sender::new(false),
        }
    }
}

impl fmt::Debug for LocalChannels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalChannels")
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

impl HostChannels for LocalChannels {
    fn open<'a>(&'a self, command: &'a Command) -> BoxFuture<'a, Result<Channel, ChannelError>> {
        Box::pin(async move {
            if self.is_closed() {
                return Err(ChannelError::new("the link was shut down"));
            }
            let mut child = tokio::process::Command::new(&command.program)
                .args(&command.args)
                .env_clear()
                .envs(self.env.iter().map(|(k, v)| (k, v)))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|error| {
                    ChannelError(format!(
                        "cannot run {}: {error}",
                        std::path::Path::new(&command.program).display()
                    ))
                })?;
            let stdin = child.stdin.take();
            let output = LocalOutput {
                stdout: child.stdout.take(),
                stderr: child.stderr.take(),
                child,
                stderr_deadline: None,
                exited: false,
                shut_down: self.shut_down.subscribe(),
                buf: vec![0; 64 * 1024],
                stderr_buf: vec![0; 4096],
            };
            Ok(Channel {
                input: Box::new(LocalInput(stdin)),
                output: Box::new(output),
            })
        })
    }

    fn shut_down(&self) {
        self.shut_down.send_replace(true);
    }

    fn is_closed(&self) -> bool {
        *self.shut_down.borrow()
    }
}

/// A local process's stdin, until it is closed.
struct LocalInput(Option<ChildStdin>);

impl ChannelInput for LocalInput {
    fn write<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), ChannelError>> {
        Box::pin(async move {
            let result = async {
                let stdin = self.0.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?;
                stdin.write_all(data).await?;
                stdin.flush().await
            }
            .await;
            result.map_err(|error| ChannelError(error.to_string()))
        })
    }

    // Only closing the pipe tells the program.
    fn finish(&mut self) -> BoxFuture<'_, ()> {
        drop(self.0.take());
        Box::pin(async {})
    }

    fn close(&mut self) -> BoxFuture<'_, ()> {
        drop(self.0.take());
        Box::pin(async {})
    }
}

/// A local process's output. Dropping it kills the process.
struct LocalOutput {
    child: Child,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    /// When to stop waiting for stderr, once stdout has ended.
    stderr_deadline: Option<Instant>,
    exited: bool,
    shut_down: watch::Receiver<bool>,
    buf: Vec<u8>,
    stderr_buf: Vec<u8>,
}

impl ChannelOutput for LocalOutput {
    fn next(&mut self) -> BoxFuture<'_, Option<ChannelEvent>> {
        Box::pin(self.next_event())
    }
}

impl LocalOutput {
    async fn next_event(&mut self) -> Option<ChannelEvent> {
        loop {
            if self.exited {
                return None;
            }
            if self.stdout.is_none() && self.stderr.is_none() {
                self.exited = true;
                let status = tokio::time::timeout(EXIT_WAIT, self.child.wait()).await;
                return match status {
                    Ok(Ok(status)) => exit_event(status),
                    _ => {
                        let _ = self.child.start_kill();
                        None
                    }
                };
            }
            let deadline = self.stderr_deadline;
            let (buf, stdout) = (&mut self.buf, &mut self.stdout);
            let (stderr_buf, stderr) = (&mut self.stderr_buf, &mut self.stderr);
            tokio::select! {
                biased;
                () = shut_down(&mut self.shut_down) => {
                    let _ = self.child.start_kill();
                    self.exited = true;
                    return None;
                }
                read = read_from(stdout.as_mut(), buf) => match read {
                    Some(n) => return Some(ChannelEvent::Stdout(buf[..n].to_vec())),
                    None => {
                        *stdout = None;
                        self.stderr_deadline = Some(Instant::now() + EXIT_WAIT);
                    }
                },
                read = read_from(stderr.as_mut(), stderr_buf) => match read {
                    Some(n) => return Some(ChannelEvent::Stderr(stderr_buf[..n].to_vec())),
                    None => *stderr = None,
                },
                () = sleep_until(deadline) => *stderr = None,
            }
        }
    }
}

/// Reads once: the bytes read, or `None` at the end. Never finishes when
/// there is nothing to read from.
async fn read_from(
    pipe: Option<&mut (impl tokio::io::AsyncRead + Unpin)>,
    buf: &mut [u8],
) -> Option<usize> {
    let Some(pipe) = pipe else {
        return std::future::pending().await;
    };
    match pipe.read(buf).await {
        Ok(0) | Err(_) => None,
        Ok(n) => Some(n),
    }
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Finishes once the link is shut down, never if it is dropped first.
async fn shut_down(rx: &mut watch::Receiver<bool>) {
    if rx.wait_for(|shut| *shut).await.is_err() {
        std::future::pending().await
    }
}

fn exit_event(status: std::process::ExitStatus) -> Option<ChannelEvent> {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => Some(ChannelEvent::Exited(code as u32)),
        (None, Some(signal)) => Some(ChannelEvent::Killed(format!("signal {signal}"))),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn drain(output: &mut dyn ChannelOutput) -> (Vec<u8>, Vec<u8>, Option<ChannelEvent>) {
        let (mut stdout, mut stderr, mut end) = (Vec::new(), Vec::new(), None);
        while let Some(event) = output.next().await {
            match event {
                ChannelEvent::Stdout(data) => stdout.extend(data),
                ChannelEvent::Stderr(data) => stderr.extend(data),
                other => end = Some(other),
            }
        }
        (stdout, stderr, end)
    }

    fn sh(script: &str) -> Command {
        Command::new("/bin/sh").arg("-c").arg(script)
    }

    #[tokio::test]
    async fn a_local_command_gets_its_stdin_and_reports_its_output_and_exit() {
        let channels = LocalChannels::new(vec![("GREETING".into(), "hello".into())]);
        let mut channel = channels
            .open(&sh("cat; echo \"$GREETING\" >&2; exit 3"))
            .await
            .unwrap();
        channel.input.write(b"from stdin\n").await.unwrap();
        channel.input.finish().await;
        let (stdout, stderr, end) = drain(&mut *channel.output).await;
        assert_eq!(stdout, b"from stdin\n");
        assert_eq!(stderr, b"hello\n");
        assert_eq!(end, Some(ChannelEvent::Exited(3)));
    }

    #[tokio::test]
    async fn shutting_down_local_channels_ends_their_commands_at_once() {
        let channels = LocalChannels::new(Vec::new());
        let mut channel = channels.open(&sh("exec sleep 60")).await.unwrap();
        assert!(!channels.is_closed());
        channels.shut_down();
        assert!(channels.is_closed());
        let ended = tokio::time::timeout(Duration::from_secs(5), drain(&mut *channel.output));
        assert!(ended.await.is_ok(), "the command outlived the shut-down");
        assert!(channels.open(&sh("true")).await.is_err());
    }

    #[test]
    fn shell_lines_quote_only_what_needs_it() {
        let command = sh("eval \"$(head -c 12)\"").args(["neno-probe", "0.0.1"]);
        assert_eq!(
            command.shell_line().unwrap(),
            "'/bin/sh' -c 'eval \"$(head -c 12)\"' neno-probe 0.0.1"
        );
        assert_eq!(
            Command::new("/srv/it's").shell_line(),
            Err(ChannelError::new(
                "\"/srv/it's\" can't be quoted for every shell"
            ))
        );
    }
}
