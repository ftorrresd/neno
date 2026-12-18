//! The command runner (ADR 0017): types the commands a Session was created
//! with into its shell, one at a time, each only at a prompt that is ready
//! for input.
//!
//! 1. Wait for the shell's integration to report a prompt (the first one,
//!    after the user's start-up files ran).
//! 2. Wait until the shell's line editor reads the terminal: the report
//!    comes from the prompt hook, before readline or ZLE takes the
//!    terminal out of canonical mode, and text typed while the terminal is
//!    still canonical is echoed by the terminal driver, not the editor.
//!    The PTY's `ICANON` flag is checked every [`EDITOR_POLL`], and must
//!    stay off for [`EDITOR_SETTLE`], so that what the editor prints as it
//!    starts (turning bracketed paste on, say) has been read first.
//! 3. Type the command and Enter (in a bracketed paste if the editor asked
//!    for those, so no key binding acts on the command's characters).
//! 4. Wait for the next prompt report: its exit status is the command's.
//!    Zero: go on with the next command at 2. Otherwise stop, and the
//!    Session raises an Alert naming the command and its status.
//!
//! The runner gives up, and the worker lists the commands not typed on the
//! Session's screen instead, when no prompt is reported, or the line editor
//! doesn't read the terminal, within [`PROMPT_TIMEOUT`]. Shells without an
//! integration never get a runner: the worker lists the commands at once.
//!
//! The attacher in Control can ask for a run again in a Session a Recipe
//! created ([`neno_proto::RunCommands`], "Run Recipe commands again"), but
//! not while one is in progress. Such a run starts at step 2 if the shell is
//! at a prompt and runs nothing, else at step 1, with the timeout counted
//! from the request.
//!
//! The runner lives only in the worker's memory: it runs whether or not
//! anything is attached, ends with the Session, and a Recovered Session has
//! none until it is asked for one. Input from attachers is not held back while it runs: both reach
//! the shell, and the runner still types only at a fresh prompt.

use std::collections::VecDeque;
use std::os::fd::AsFd;
use std::time::Duration;

use neno_proto::{
    Alert, Body, CommandFailed, CommandsRunning, Envelope, ErrorCode, ProtocolError, RunCommands,
};
use rustix::termios::{LocalModes, tcgetattr, tcgetpgrp};
use tokio::time::Instant;

use super::clients::ClientId;
use super::{SessionState, log, programs};
use crate::recipe;

/// How long the runner waits for a prompt that is ready for input: the
/// shell's first one, counted from its start, or the line editor after any
/// later one. `NENO_TEST_PROMPT_TIMEOUT_MS` replaces it in tests.
pub(super) const PROMPT_TIMEOUT: Duration = Duration::from_secs(30);

/// The variable that replaces [`PROMPT_TIMEOUT`] in tests.
pub const PROMPT_TIMEOUT_OVERRIDE: &str = "NENO_TEST_PROMPT_TIMEOUT_MS";

/// How often the runner checks whether the line editor reads the terminal.
const EDITOR_POLL: Duration = Duration::from_millis(10);

/// How long the line editor must have been reading before the runner types.
const EDITOR_SETTLE: Duration = Duration::from_millis(30);

/// [`PROMPT_TIMEOUT`], or the test override.
pub(super) fn prompt_timeout() -> Duration {
    std::env::var(PROMPT_TIMEOUT_OVERRIDE)
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(PROMPT_TIMEOUT, Duration::from_millis)
}

/// Types a list of commands; see the module docs.
#[derive(Debug)]
pub(super) struct Runner {
    /// Commands not typed yet, in order.
    pending: VecDeque<String>,
    /// How many commands there were.
    total: usize,
    stage: Stage,
    timeout: Duration,
}

#[derive(Debug)]
enum Stage {
    /// Waiting for a prompt report until `give_up_at`.
    Prompt { give_up_at: Instant },
    /// A prompt was reported: waiting for the line editor to read the
    /// terminal, checking at `check_at`, until `give_up_at`. `reads_since`:
    /// when it was first seen reading.
    Editor {
        check_at: Instant,
        give_up_at: Instant,
        reads_since: Option<Instant>,
    },
    /// `command` was typed: waiting for the prompt after it, however long
    /// it runs.
    Running { command: String },
}

/// What the worker does next for the runner.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// Nothing yet.
    Wait,
    /// Type this command, then Enter.
    Type(String),
    /// Every command ran and succeeded. The runner is done.
    Finished,
    /// A command failed; the rest were not typed. The runner is done.
    Failed {
        /// The command.
        command: String,
        /// Its exit status.
        exit_status: i32,
        /// The commands after it.
        skipped: Vec<String>,
    },
    /// No prompt was ready in time; these commands were not typed. The
    /// runner is done.
    GaveUp {
        /// Whether a prompt was ever reported.
        prompted: bool,
        /// The commands not typed.
        commands: Vec<String>,
    },
}

impl Runner {
    /// A runner for `commands`, which the shell started at `now` will get
    /// once it reports its first prompt. `None` if there are none.
    pub(super) fn new(commands: Vec<String>, now: Instant, timeout: Duration) -> Option<Runner> {
        if commands.is_empty() {
            return None;
        }
        Some(Runner {
            total: commands.len(),
            pending: commands.into(),
            stage: Stage::Prompt {
                give_up_at: now + timeout,
            },
            timeout,
        })
    }

    /// A runner for `commands`, asked for while the shell is at a prompt
    /// that ran nothing since: it types the first once the line editor
    /// reads the terminal. `None` if there are none.
    pub(super) fn at_prompt(
        commands: Vec<String>,
        now: Instant,
        timeout: Duration,
    ) -> Option<Runner> {
        let mut runner = Runner::new(commands, now, timeout)?;
        runner.stage = Stage::Editor {
            check_at: now,
            give_up_at: now + timeout,
            reads_since: None,
        };
        Some(runner)
    }

    /// When [`Runner::tick`] has something to do.
    pub(super) fn deadline(&self) -> Option<Instant> {
        match self.stage {
            Stage::Prompt { give_up_at } => Some(give_up_at),
            Stage::Editor { check_at, .. } => Some(check_at),
            Stage::Running { .. } => None,
        }
    }

    /// Which command (counted from 1) was typed last, of how many.
    pub(super) fn progress(&self) -> (usize, usize) {
        let typed = self.total - self.pending.len();
        (typed, self.total)
    }

    /// The shell reported a prompt, seeing `exit_status`.
    pub(super) fn prompt(&mut self, exit_status: i32, now: Instant) -> Step {
        let ready = Stage::Editor {
            check_at: now,
            give_up_at: now + self.timeout,
            reads_since: None,
        };
        match std::mem::replace(&mut self.stage, ready) {
            Stage::Prompt { .. } | Stage::Editor { .. } => Step::Wait,
            Stage::Running { command } if exit_status != 0 => Step::Failed {
                command,
                exit_status,
                skipped: self.pending.drain(..).collect(),
            },
            Stage::Running { .. } if self.pending.is_empty() => Step::Finished,
            Stage::Running { .. } => Step::Wait,
        }
    }

    /// The deadline passed. `editor_reads` says whether the shell's line
    /// editor reads the terminal now.
    pub(super) fn tick(&mut self, now: Instant, editor_reads: impl FnOnce() -> bool) -> Step {
        match self.stage {
            Stage::Prompt { give_up_at } if now >= give_up_at => Step::GaveUp {
                prompted: false,
                commands: self.pending.drain(..).collect(),
            },
            Stage::Editor {
                give_up_at,
                reads_since,
                ..
            } => {
                let reads_since = editor_reads().then(|| reads_since.unwrap_or(now));
                match reads_since {
                    Some(since) if now >= since + EDITOR_SETTLE => {
                        let Some(command) = self.pending.pop_front() else {
                            return Step::Finished;
                        };
                        self.stage = Stage::Running {
                            command: command.clone(),
                        };
                        Step::Type(command)
                    }
                    None if now >= give_up_at => Step::GaveUp {
                        prompted: true,
                        commands: self.pending.drain(..).collect(),
                    },
                    _ => {
                        self.stage = Stage::Editor {
                            check_at: now + EDITOR_POLL,
                            give_up_at,
                            reads_since,
                        };
                        Step::Wait
                    }
                }
            }
            Stage::Prompt { .. } | Stage::Running { .. } => Step::Wait,
        }
    }
}

/// The bytes that type `command` and Enter. In a bracketed paste when the
/// line editor turned those on, so that its key bindings (a space that
/// expands history, a sequence bound to a widget) leave the command as it
/// is.
pub(super) fn keystrokes(command: &str, bracketed_paste: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(command.len() + 13);
    if bracketed_paste {
        bytes.extend_from_slice(b"\x1b[200~");
        bytes.extend_from_slice(command.as_bytes());
        bytes.extend_from_slice(b"\x1b[201~");
    } else {
        bytes.extend_from_slice(command.as_bytes());
    }
    bytes.push(b'\r');
    bytes
}

/// Lines for the Session's screen, each marked as neno's, starting on a
/// line of its own if `fresh_line`.
pub(super) fn banner(lines: &[String], fresh_line: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    if fresh_line {
        bytes.extend_from_slice(b"\r\n");
    }
    for line in lines {
        bytes.extend_from_slice(b"\x1b[1mneno:\x1b[22m ");
        // Nothing in a line may act on the terminal.
        bytes.extend(
            line.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>()
                .into_bytes(),
        );
        bytes.extend_from_slice(b"\r\n");
    }
    bytes
}

/// The banner's lines for commands that were not typed, after `why`.
pub(super) fn not_typed(why: &str, commands: &[String]) -> Vec<String> {
    let mut lines = vec![why.to_owned()];
    lines.extend(commands.iter().map(|command| format!("  {command}")));
    lines
}

/// Whether the shell's line editor reads the terminal: the PTY is out of
/// canonical mode.
fn editor_reads(pty: impl AsFd) -> bool {
    tcgetattr(pty).is_ok_and(|termios| !termios.local_modes.contains(LocalModes::ICANON))
}

/// The DEC private mode for bracketed paste.
const BRACKETED_PASTE: u16 = 2004;

impl SessionState {
    /// A request to run commands again: from the attacher in Control, in a
    /// Session a Recipe created, while no run is in progress. Then the same
    /// rules as for the commands a Session is created with apply.
    pub(super) fn run_commands(
        &mut self,
        id: ClientId,
        request_id: u64,
        run: RunCommands,
    ) -> Result<(), ProtocolError> {
        self.clients
            .control
            .check(id, run.control_token, request_id)?;
        if self.record.recipe.is_none() {
            return Err(ProtocolError::new(
                ErrorCode::NoRecipe,
                request_id,
                "no Recipe created this Session, so it has no commands to run again",
            ));
        }
        if self.runner.is_some() {
            return Err(ProtocolError::new(
                ErrorCode::RunInProgress,
                request_id,
                "the Session's commands are still being run",
            ));
        }
        if run.commands.is_empty() {
            return Err(ProtocolError::new(
                ErrorCode::InvalidArgument,
                request_id,
                "there are no commands to run",
            ));
        }
        recipe::check_commands(&run.commands).map_err(|error| {
            ProtocolError::new(ErrorCode::InvalidArgument, request_id, error.to_string())
        })?;
        self.clients.send(
            id,
            Envelope::request(request_id, Body::CommandsRunning(CommandsRunning {})),
        );
        let count = run.commands.len();
        if self.integration.is_none() {
            log(format_args!(
                "asked to run {count} commands again; listed: the shell has no integration"
            ));
            let shell = self
                .record
                .shell
                .path
                .file_name()
                .map_or_else(|| "this shell".into(), |name| name.to_string_lossy());
            let lines = not_typed(
                &format!(
                    "neno can only type commands into bash or zsh, not {shell}, \
                     so it didn't type these:"
                ),
                &run.commands,
            );
            self.forward_output(&banner(&lines, true));
            return Ok(());
        }
        let now = Instant::now();
        let at_prompt = self.prompt.is_some() && self.shell_in_foreground();
        self.runner = if at_prompt {
            Runner::at_prompt(run.commands, now, prompt_timeout())
        } else {
            Runner::new(run.commands, now, prompt_timeout())
        };
        log(format_args!(
            "asked to run {count} commands again; typing them {}",
            if at_prompt {
                "at the prompt"
            } else {
                "at the next prompt"
            }
        ));
        Ok(())
    }

    /// Whether the shell runs nothing in the terminal's foreground: no job
    /// of it, and no subshell, reads the terminal now.
    pub(super) fn shell_in_foreground(&self) -> bool {
        let shell = self.record.shell.pid;
        tcgetpgrp(&self.pty_master).is_ok_and(|group| {
            let group = group.as_raw_nonzero().get() as u32;
            group == shell && !programs::runs_in_foreground(shell, group)
        })
    }

    /// The runner's deadline passed.
    pub(super) fn tick_runner(&mut self) {
        let Some(runner) = &mut self.runner else {
            return;
        };
        let pty = &self.pty_master;
        let step = runner.tick(Instant::now(), || editor_reads(pty));
        self.take_step(step);
    }

    /// The shell reported a prompt that saw `exit_status`.
    pub(super) fn prompt_for_runner(&mut self, exit_status: i32) {
        let Some(runner) = &mut self.runner else {
            return;
        };
        let step = runner.prompt(exit_status, Instant::now());
        self.take_step(step);
    }

    fn take_step(&mut self, step: Step) {
        let Some(runner) = &self.runner else {
            return;
        };
        let (typed, total) = runner.progress();
        match step {
            Step::Wait => {}
            Step::Type(command) => {
                log(format_args!("typing command {typed} of {total}"));
                let paste = self.terminal.dec_mode(BRACKETED_PASTE);
                self.queue_input(&keystrokes(&command, paste));
            }
            Step::Finished => {
                log(format_args!("all {total} commands ran"));
                self.runner = None;
            }
            Step::Failed {
                command,
                exit_status,
                skipped,
            } => {
                log(format_args!(
                    "command {typed} of {total} exited with status {exit_status}; \
                     the rest are not typed"
                ));
                self.runner = None;
                let mut body = format!("`{command}` exited with status {exit_status}.");
                match skipped.len() {
                    0 => {}
                    1 => body.push_str(" The command after it was not run."),
                    n => body.push_str(&format!(" The {n} commands after it were not run.")),
                }
                self.raise_alert(Alert {
                    title: "A command failed".to_owned(),
                    body,
                    command_failed: Some(CommandFailed {
                        command,
                        exit_status,
                    }),
                    ..Alert::default()
                });
            }
            Step::GaveUp { prompted, commands } => {
                let seconds = runner.timeout.as_secs_f32();
                log(format_args!(
                    "no prompt was ready for typing in {seconds} s; {} commands listed instead",
                    commands.len()
                ));
                self.runner = None;
                let why = if prompted {
                    format!(
                        "The shell's prompt didn't take typing within {seconds} seconds, \
                         so neno didn't type these commands:"
                    )
                } else {
                    format!(
                        "The shell didn't report a prompt within {seconds} seconds, \
                         so neno didn't type these commands:"
                    )
                };
                self.forward_output(&banner(&not_typed(&why, &commands), true));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(commands: &[&str]) -> (Runner, Instant) {
        let now = Instant::now();
        let runner = Runner::new(
            commands.iter().map(|c| c.to_string()).collect(),
            now,
            Duration::from_secs(30),
        )
        .unwrap();
        (runner, now)
    }

    #[test]
    fn types_each_command_once_its_editor_reads_after_a_prompt() {
        let (mut runner, now) = start(&["one", "two"]);
        assert_eq!(runner.deadline(), Some(now + Duration::from_secs(30)));
        // Nothing before the first prompt.
        assert_eq!(runner.tick(now, || true), Step::Wait);
        assert_eq!(runner.prompt(0, now), Step::Wait);
        assert_eq!(runner.deadline(), Some(now));
        // The editor doesn't read yet: check again soon.
        assert_eq!(runner.tick(now, || false), Step::Wait);
        assert_eq!(runner.deadline(), Some(now + EDITOR_POLL));
        // It reads, but only just; then it stopped again.
        let t = now + EDITOR_POLL;
        assert_eq!(runner.tick(t, || true), Step::Wait);
        assert_eq!(runner.tick(t + EDITOR_POLL, || false), Step::Wait);
        assert_eq!(runner.tick(t + 2 * EDITOR_POLL, || true), Step::Wait);
        let t = t + 2 * EDITOR_POLL + EDITOR_SETTLE;
        assert_eq!(runner.tick(t, || true), Step::Type("one".into()));
        assert_eq!(runner.deadline(), None);
        assert_eq!(runner.progress(), (1, 2));
        assert_eq!(runner.prompt(0, t), Step::Wait);
        assert_eq!(runner.tick(t, || true), Step::Wait);
        assert_eq!(
            runner.tick(t + EDITOR_SETTLE, || true),
            Step::Type("two".into())
        );
        assert_eq!(runner.prompt(0, t), Step::Finished);
    }

    #[test]
    fn a_failing_command_stops_the_rest() {
        let (mut runner, now) = start(&["one", "two", "three"]);
        runner.prompt(0, now);
        runner.tick(now, || true);
        assert_eq!(
            runner.tick(now + EDITOR_SETTLE, || true),
            Step::Type("one".into())
        );
        assert_eq!(
            runner.prompt(2, now),
            Step::Failed {
                command: "one".into(),
                exit_status: 2,
                skipped: vec!["two".into(), "three".into()],
            }
        );
    }

    #[test]
    fn gives_up_without_a_prompt_or_an_editor_in_time() {
        let (mut runner, now) = start(&["one"]);
        let late = now + Duration::from_secs(30);
        assert_eq!(
            runner.tick(late, || true),
            Step::GaveUp {
                prompted: false,
                commands: vec!["one".into()],
            }
        );
        let (mut runner, now) = start(&["one", "two"]);
        runner.prompt(0, now);
        assert_eq!(
            runner.tick(now + Duration::from_secs(30), || false),
            Step::GaveUp {
                prompted: true,
                commands: vec!["one".into(), "two".into()],
            }
        );
    }

    #[test]
    fn a_run_asked_for_at_a_prompt_starts_at_the_editor() {
        let now = Instant::now();
        let mut runner = Runner::at_prompt(
            vec!["one".into(), "two".into()],
            now,
            Duration::from_secs(30),
        )
        .unwrap();
        assert_eq!(runner.deadline(), Some(now));
        assert_eq!(runner.tick(now, || true), Step::Wait);
        assert_eq!(
            runner.tick(now + EDITOR_SETTLE, || true),
            Step::Type("one".into())
        );
        assert_eq!(runner.prompt(0, now), Step::Wait);
        // The editor never reads again: give up on the rest.
        assert_eq!(
            runner.tick(now + Duration::from_secs(30), || false),
            Step::GaveUp {
                prompted: true,
                commands: vec!["two".into()],
            }
        );
        assert!(Runner::at_prompt(Vec::new(), now, Duration::from_secs(30)).is_none());
    }

    #[test]
    fn keystrokes_and_banners() {
        assert_eq!(keystrokes("ls -l", false), b"ls -l\r");
        assert_eq!(keystrokes("ls -l", true), b"\x1b[200~ls -l\x1b[201~\r");
        assert_eq!(
            banner(&["a\x1bb".to_owned()], true),
            b"\r\n\x1b[1mneno:\x1b[22m a b\r\n"
        );
    }
}
