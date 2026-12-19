//! Running neno's install scripts on a Host.
//!
//! A script travels as the first bytes of a channel's stdin. The command
//! itself is one line that every login shell (sh, bash, zsh, ksh,
//! fish, csh) reads the same way: `sh -c 'eval "$(head -c LENGTH)"' NAME
//! ARGS...`. `head -c` reads exactly the script, so whatever follows on
//! stdin (the binary, the Client's answers) is left for the script.
//!
//! Each script first prints a line naming itself. Anything on stdout before
//! that line came from the user's login scripts.

use std::time::Duration;

use super::error::{InstallError, Step};
use crate::channel::{ChannelEvent, ChannelInput, ChannelOutput, Command, HostChannels};

const COMMON: &str = include_str!("common.sh");

/// The most stderr kept for error messages.
const STDERR_LIMIT: usize = 16 * 1024;

/// The most stdout accepted before the script's first line.
const NOISE_LIMIT: usize = 64 * 1024;

/// A script running on the Host.
pub(crate) struct Script {
    step: Step,
    output: Box<dyn ChannelOutput>,
    input: Box<dyn ChannelInput>,
    /// What it printed so far.
    printed: Output,
}

/// What the script has printed so far.
#[derive(Default)]
struct Output {
    started: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    exit_status: Option<u32>,
    closed: bool,
}

impl Script {
    /// Starts `body` (after the common prelude) with `args`, which must be
    /// plain words (see [`is_word`]).
    pub(crate) async fn start(
        channels: &dyn HostChannels,
        step: Step,
        body: &str,
        args: &[&str],
    ) -> Result<Script, InstallError> {
        debug_assert!(args.iter().all(|arg| is_word(arg)), "{args:?}");
        let text = format!("{COMMON}\n{body}");
        let command = Command::new("sh")
            .arg("-c")
            .arg(format!("eval \"$(head -c {})\"", text.len()))
            .arg(step.script_name())
            .args(args);
        let mut channel = channels.open(&command).await?;
        channel.input.write(text.as_bytes()).await?;
        Ok(Script {
            step,
            output: channel.output,
            input: channel.input,
            printed: Output::default(),
        })
    }

    /// The next line the script printed, or `None` once it has ended. Fails
    /// with [`InstallError::NoisyLoginScripts`] when the user's login
    /// scripts printed text first, and with [`InstallError::TimedOut`] when
    /// nothing arrives within `timeout`.
    pub(crate) async fn line(&mut self, timeout: Duration) -> Result<Option<String>, InstallError> {
        loop {
            if let Some(line) = self.printed.take_line(self.step)? {
                return Ok(Some(line));
            }
            if self.printed.closed {
                return if self.printed.started {
                    Ok(None)
                } else {
                    Err(self.printed.failure(self.step))
                };
            }
            match tokio::time::timeout(timeout, self.output.next()).await {
                Err(_) => {
                    return Err(InstallError::TimedOut {
                        step: self.step,
                        after: timeout,
                    });
                }
                Ok(message) => self.printed.receive(message),
            }
        }
    }

    /// Sends bytes to the script's stdin.
    pub(crate) async fn send(&mut self, bytes: &[u8]) -> Result<(), InstallError> {
        self.input.write(bytes).await?;
        Ok(())
    }

    /// Sends `bytes` in chunks while watching the script's output, so that a
    /// script that stops reading can't stall the upload. Calls `progress`
    /// with the bytes sent so far after each chunk. Stops early, without an
    /// error, when the script prints a line or ends first (its lines say
    /// why). Fails when no chunk goes out within `timeout`.
    pub(crate) async fn upload(
        &mut self,
        bytes: &[u8],
        chunk: usize,
        timeout: Duration,
        mut progress: impl FnMut(u64),
    ) -> Result<(), InstallError> {
        let mut sent = 0;
        for piece in bytes.chunks(chunk.max(1)) {
            let send = self.input.write(piece);
            tokio::pin!(send);
            let stalled = tokio::time::sleep(timeout);
            tokio::pin!(stalled);
            loop {
                tokio::select! {
                    result = &mut send => {
                        result?;
                        break;
                    }
                    message = self.output.next() => {
                        self.printed.receive(message);
                        if self.printed.closed || self.printed.stdout.contains(&b'\n') {
                            return Ok(());
                        }
                    }
                    () = &mut stalled => {
                        return Err(InstallError::TimedOut { step: self.step, after: timeout });
                    }
                }
            }
            sent += piece.len() as u64;
            progress(sent);
        }
        Ok(())
    }

    /// The script's exit status, once it has ended.
    pub(crate) fn exit_status(&self) -> Option<u32> {
        self.printed.exit_status
    }

    /// The stderr the script wrote so far, for error messages.
    pub(crate) fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.printed.stderr)
            .trim()
            .to_owned()
    }
}

impl Output {
    fn receive(&mut self, event: Option<ChannelEvent>) {
        match event {
            Some(ChannelEvent::Stdout(data)) => self.stdout.extend_from_slice(&data),
            Some(ChannelEvent::Stderr(data)) => {
                let room = STDERR_LIMIT.saturating_sub(self.stderr.len());
                self.stderr.extend_from_slice(&data[..data.len().min(room)]);
            }
            Some(ChannelEvent::Exited(status)) => self.exit_status = Some(status),
            Some(ChannelEvent::Killed(_)) => {}
            Some(ChannelEvent::Refused) | None => self.closed = true,
        }
    }

    /// A complete line, once the script's first line has been seen.
    fn take_line(&mut self, step: Step) -> Result<Option<String>, InstallError> {
        if !self.started {
            let marker = format!("{} 1\n", step.script_name());
            match find(&self.stdout, marker.as_bytes()) {
                Some(0) => {
                    self.stdout.drain(..marker.len());
                    self.started = true;
                }
                Some(at) => {
                    return Err(InstallError::NoisyLoginScripts {
                        output: String::from_utf8_lossy(&self.stdout[..at]).into_owned(),
                    });
                }
                None if self.stdout.len() > NOISE_LIMIT => {
                    return Err(InstallError::NoisyLoginScripts {
                        output: String::from_utf8_lossy(&self.stdout[..NOISE_LIMIT]).into_owned(),
                    });
                }
                None => return Ok(None),
            }
        }
        let Some(end) = self.stdout.iter().position(|&b| b == b'\n') else {
            return Ok(None);
        };
        let line: Vec<u8> = self.stdout.drain(..=end).collect();
        Ok(Some(
            String::from_utf8_lossy(&line[..line.len() - 1]).into_owned(),
        ))
    }

    /// Why the script ended before printing its first line.
    fn failure(&self, step: Step) -> InstallError {
        let mut output = String::from_utf8_lossy(&self.stderr).into_owned();
        if !self.stdout.is_empty() {
            output.push('\n');
            output.push_str(&String::from_utf8_lossy(&self.stdout));
        }
        InstallError::ScriptFailed {
            step,
            exit_status: self.exit_status,
            output: output.trim().to_owned(),
        }
    }
}

/// Whether `arg` can go on the exec line unquoted in every shell.
pub(crate) fn is_word(arg: &str) -> bool {
    !arg.is_empty()
        && arg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
