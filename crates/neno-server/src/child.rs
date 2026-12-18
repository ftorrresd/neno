//! Waiting for a child process with a deadline, reading its output while it
//! runs: a child that fills its stdout pipe before exiting would otherwise
//! block until the deadline.

use std::io::{self, Read};
use std::process::{Child, ExitStatus};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Why a child gave no result.
#[derive(Debug)]
pub enum WaitError {
    /// It ran past the deadline, and was killed.
    TimedOut(Duration),
    /// Waiting for it, or reading its output, failed.
    Io(io::Error),
}

impl std::fmt::Display for WaitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WaitError::TimedOut(after) => write!(f, "it took longer than {after:?}"),
            WaitError::Io(error) => error.fmt(f),
        }
    }
}

/// Waits up to `timeout` for `child` to exit while reading up to `limit`
/// bytes of its stdout (piped; more is read and dropped, so the child never
/// blocks on it), and returns its status and output. A child still running
/// at the deadline is killed.
pub fn wait_with_output(
    mut child: Child,
    timeout: Duration,
    limit: usize,
) -> Result<(ExitStatus, Vec<u8>), WaitError> {
    let deadline = Instant::now() + timeout;
    let (sender, output) = mpsc::channel();
    if let Some(mut stdout) = child.stdout.take() {
        thread::spawn(move || {
            let mut kept = Vec::new();
            let mut buffer = [0u8; 16 * 1024];
            let result = loop {
                match stdout.read(&mut buffer) {
                    Ok(0) => break Ok(kept),
                    Ok(n) => {
                        let room = limit.saturating_sub(kept.len());
                        kept.extend_from_slice(&buffer[..n.min(room)]);
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => break Err(error),
                }
            };
            let _ = sender.send(result);
        });
    } else {
        let _ = sender.send(Ok(Vec::new()));
    }
    let killed = |child: &mut Child| {
        let _ = child.kill();
        let _ = child.wait();
        WaitError::TimedOut(timeout)
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => return Err(killed(&mut child)),
            Err(error) => return Err(WaitError::Io(error)),
        }
    };
    // Something the child started may still hold the pipe open: the
    // deadline holds for the output too.
    let left = deadline.saturating_duration_since(Instant::now());
    match output.recv_timeout(left) {
        Ok(Ok(printed)) => Ok((status, printed)),
        Ok(Err(error)) => Err(WaitError::Io(error)),
        Err(_) => Err(WaitError::TimedOut(timeout)),
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use super::*;

    fn sh(script: &str) -> Child {
        Command::new("/bin/sh")
            .args(["-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    }

    #[test]
    fn a_child_that_prints_more_than_a_pipe_holds_is_not_kept_waiting() {
        let started = Instant::now();
        let (status, printed) = wait_with_output(
            sh("head -c 1000000 /dev/zero; exit 3"),
            Duration::from_secs(20),
            usize::MAX,
        )
        .unwrap();
        assert_eq!(status.code(), Some(3));
        assert_eq!(printed.len(), 1_000_000);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn output_past_the_limit_is_dropped() {
        let (_, printed) = wait_with_output(
            sh("head -c 100000 /dev/zero"),
            Duration::from_secs(20),
            1000,
        )
        .unwrap();
        assert_eq!(printed.len(), 1000);
    }

    #[test]
    fn a_child_past_the_deadline_is_killed() {
        let started = Instant::now();
        let error = wait_with_output(sh("sleep 30"), Duration::from_millis(200), 10).unwrap_err();
        assert!(matches!(error, WaitError::TimedOut(_)), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
