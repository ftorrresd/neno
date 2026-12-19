//! The programs running in a Session: every process in its shell's POSIX
//! session. The shell calls `setsid()` before it starts (see
//! [`super::shell`]), so the session's ID is the shell's PID, and every job
//! it starts stays in it unless the job calls `setsid()` itself (a daemon
//! does; such a program has left the Session on purpose).
//!
//! Terminating a Session hangs up the shell and the terminal's foreground
//! programs, the way a closing terminal would; the shell hangs up its own
//! jobs as it exits. What is left once the shell is gone is hung up then,
//! and whatever is still there after a grace period is killed.
//!
//! Hanging up the rest only after the shell matters: the shell's own
//! subshells (a prompt theme's background worker, say) are copies of the
//! interactive shell, and one hung up runs its exit too, which for zsh
//! means writing `$HISTFILE` under `$HISTFILE.LOCK`. The shell, exiting at
//! the same time, kills such workers, and one killed while it held the lock
//! left a lock that made every other zsh of the user put off writing its
//! history for ten seconds.

use std::fs;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};
use tokio::time::{Instant, sleep};

use crate::identity::read_stat;

/// How long programs get to exit after the hang-up before they are killed.
pub const GRACE: Duration = Duration::from_secs(2);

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
pub fn signal_programs(shell: u32, signal: Signal) {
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

/// Hangs up the shell and the programs in the terminal's foreground
/// process group, as a terminal closing does: SIGHUP, then SIGCONT so that
/// stopped ones wake up to handle it. The others are left to the shell,
/// and to [`hang_up_the_rest`] once it is gone.
pub fn hang_up(shell: u32) {
    let foreground = read_stat(shell).ok().and_then(|stat| stat.terminal_group);
    let hung_up: Vec<u32> = programs(shell)
        .into_iter()
        .filter(|&pid| {
            pid == shell
                || foreground.is_some_and(|group| read_stat(pid).is_ok_and(|s| s.pgrp == group))
        })
        .collect();
    for signal in [Signal::HUP, Signal::CONT] {
        for &pid in &hung_up {
            signal_process(pid, signal);
        }
    }
}

/// Hangs up every program left in the session, once its shell is gone.
pub fn hang_up_the_rest(shell: u32) {
    signal_programs(shell, Signal::HUP);
    signal_programs(shell, Signal::CONT);
}

/// Once the hung-up shell is gone: hangs up the rest, waits until
/// `deadline` for them to exit, then kills what is left, again and again
/// until none is (one may fork while it is killed).
pub async fn finish(shell: u32, deadline: Instant) {
    hang_up_the_rest(shell);
    while Instant::now() < deadline && !programs(shell).is_empty() {
        sleep(POLL).await;
    }
    let give_up = Instant::now() + GRACE;
    while Instant::now() < give_up && !programs(shell).is_empty() {
        signal_programs(shell, Signal::KILL);
        sleep(POLL).await;
    }
}
