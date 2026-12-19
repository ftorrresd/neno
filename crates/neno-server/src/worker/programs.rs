//! The programs running in a Session: every process in its shell's POSIX
//! session. The shell calls `setsid()` before it starts (see
//! [`super::shell`]), so the session's ID is the shell's PID, and every job
//! it starts stays in it unless the job calls `setsid()` itself (a daemon
//! does; such a program has left the Session on purpose).
//!
//! Terminating a Session ([`Ending`]) hangs up the shell and the
//! terminal's foreground programs, the way a closing terminal would; the
//! shell hangs up its own jobs as it exits. What is left is hung up once
//! the shell is gone, or after [`SHELL_GRACE`] if it hasn't exited by then
//! (it ignores the hang-up, or is slow), and whatever is still there
//! [`REST_GRACE`] after that is killed.
//!
//! Hanging up the rest only after the shell matters: the shell's own
//! subshells (a prompt theme's background worker, say) are copies of the
//! interactive shell, and one hung up runs its exit too, which for zsh
//! means writing `$HISTFILE` under `$HISTFILE.LOCK`. The shell, exiting at
//! the same time, kills such workers, and one killed while it held the lock
//! left a lock that made every other zsh of the user put off writing its
//! history for ten seconds.

use std::fs;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};

use crate::identity::read_stat;

/// How long the hung-up shell gets to exit before the rest are hung up
/// anyway.
const SHELL_GRACE: Duration = Duration::from_secs(1);

/// How long the rest get after their hang-up before what is left is
/// killed: with [`SHELL_GRACE`], at most 2 s after Terminate.
const REST_GRACE: Duration = Duration::from_secs(1);

/// How long programs are killed, again and again (one may fork while it
/// is killed), before giving up.
const KILL_TIMEOUT: Duration = Duration::from_secs(2);

/// How often to look again while waiting for programs to exit.
const POLL: Duration = Duration::from_millis(50);

/// The live (not zombie) processes in the session led by `shell`.
pub fn programs(shell: u32) -> Vec<u32> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&pid| {
            read_stat(pid)
                .is_ok_and(|stat| stat.session == shell && !matches!(stat.state, 'Z' | 'X'))
        })
        .collect()
}

/// Whether a program other than `shell` runs in the process group
/// `foreground` (the terminal's foreground group): a job the shell started,
/// or a subshell of its own group (a command substitution, say).
pub fn runs_in_foreground(shell: u32, foreground: u32) -> bool {
    programs(shell)
        .into_iter()
        .filter(|&pid| pid != shell)
        .any(|pid| read_stat(pid).is_ok_and(|stat| stat.pgrp == foreground))
}

/// Sends `signal` to every program in the session led by `shell`.
fn signal_programs(shell: u32, signal: Signal) {
    for pid in programs(shell) {
        signal_process(pid, signal);
    }
}

fn signal_process(pid: u32, signal: Signal) {
    if let Some(pid) = Pid::from_raw(pid as i32) {
        // It may have exited since, or be another user's (a setuid
        // program): either way there is nothing more to do.
        let _ = kill_process(pid, signal);
    }
}

/// Sends SIGHUP and then SIGCONT, so that stopped ones wake up to handle
/// it, to each of `pids`.
fn hang_up_each(pids: &[u32]) {
    for signal in [Signal::HUP, Signal::CONT] {
        for &pid in pids {
            signal_process(pid, signal);
        }
    }
}

/// Hangs up the shell and the programs in the terminal's foreground
/// process group, as a terminal closing does. The others are left to the
/// shell, and to [`hang_up_the_rest`].
fn hang_up(shell: u32) {
    let foreground = read_stat(shell).ok().and_then(|stat| stat.terminal_group);
    let pids: Vec<u32> = programs(shell)
        .into_iter()
        .filter(|&pid| {
            pid == shell
                || foreground.is_some_and(|group| read_stat(pid).is_ok_and(|s| s.pgrp == group))
        })
        .collect();
    hang_up_each(&pids);
}

/// Hangs up every program left in the session.
fn hang_up_the_rest(shell: u32) {
    hang_up_each(&programs(shell));
}

/// Ending a Session's programs, as Terminate does (see the module docs),
/// one step at a time: [`Ending::start`] hangs up the shell and the
/// terminal's foreground, [`Ending::step`] does what is due and says when
/// to look again. [`Ending::run`] and [`Ending::finish`] drive it to the
/// end, blocking and async.
pub struct Ending {
    shell: u32,
    started: Instant,
    /// When the rest were hung up.
    rest_hung_up: Option<Instant>,
}

impl Ending {
    /// Hangs up the shell and the terminal's foreground programs.
    pub fn start(shell: u32) -> Ending {
        hang_up(shell);
        Ending {
            shell,
            started: Instant::now(),
            rest_hung_up: None,
        }
    }

    /// Does what is due now: hangs up the rest once the shell is gone or
    /// after [`SHELL_GRACE`], and kills what is left [`REST_GRACE`] after
    /// that. Returns when to look again, or `None` once no program is
    /// left (or after [`KILL_TIMEOUT`] of killing, if one won't die).
    pub fn step(&mut self) -> Option<Instant> {
        let now = Instant::now();
        let left = programs(self.shell);
        if left.is_empty() {
            return None;
        }
        let shell_due = self.started + SHELL_GRACE;
        if self.rest_hung_up.is_none() && (!left.contains(&self.shell) || now >= shell_due) {
            hang_up_the_rest(self.shell);
            self.rest_hung_up = Some(now);
        }
        let Some(hung_up) = self.rest_hung_up else {
            return Some((now + POLL).min(shell_due));
        };
        let kill_at = hung_up + REST_GRACE;
        if now < kill_at {
            return Some((now + POLL).min(kill_at));
        }
        if now >= kill_at + KILL_TIMEOUT {
            return None;
        }
        signal_programs(self.shell, Signal::KILL);
        Some(now + POLL)
    }

    /// Steps until no program is left, blocking.
    pub fn run(mut self) {
        while let Some(at) = self.step() {
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
        }
    }

    /// Steps until no program is left: once the shell has exited.
    pub async fn finish(mut self) {
        while let Some(at) = self.step() {
            tokio::time::sleep(at.saturating_duration_since(Instant::now())).await;
        }
    }
}
