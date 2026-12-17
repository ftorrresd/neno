//! Process identity: a PID alone can be reused after its process exits, and
//! after a reboot every PID means something else. A process is identified by
//! the boot it runs in plus its PID plus the time it started.

use std::fs;
use std::io;

use serde::{Deserialize, Serialize};

/// Identifies one process across PID reuse and reboots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    /// The process ID.
    pub pid: u32,
    /// The kernel's boot ID when the process was recorded.
    pub boot_id: String,
    /// When the process started, in clock ticks since boot (field 22 of
    /// `/proc/<pid>/stat`).
    pub start_time: u64,
}

impl ProcessIdentity {
    /// The identity of the calling process.
    pub fn current() -> io::Result<ProcessIdentity> {
        ProcessIdentity::of(std::process::id())
    }

    /// The identity of a running process.
    pub fn of(pid: u32) -> io::Result<ProcessIdentity> {
        let stat = read_stat(pid)?;
        Ok(ProcessIdentity {
            pid,
            boot_id: boot_id()?,
            start_time: stat.start_time,
        })
    }

    /// Whether this exact process is still running: same boot, and the PID
    /// belongs to a live (not zombie) process that started at the same time.
    pub fn is_running(&self) -> bool {
        let Ok(boot_id) = boot_id() else {
            return false;
        };
        if boot_id != self.boot_id {
            return false;
        }
        match read_stat(self.pid) {
            Ok(stat) => stat.start_time == self.start_time && !matches!(stat.state, 'Z' | 'X'),
            Err(_) => false,
        }
    }
}

/// The kernel's boot ID, which changes at every boot.
pub fn boot_id() -> io::Result<String> {
    Ok(fs::read_to_string("/proc/sys/kernel/random/boot_id")?
        .trim()
        .to_owned())
}

struct Stat {
    state: char,
    start_time: u64,
}

fn read_stat(pid: u32) -> io::Result<Stat> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    parse_stat(&stat)
        .ok_or_else(|| io::Error::other(format!("unexpected /proc/{pid}/stat: {stat:?}")))
}

/// Parses `pid (comm) state ppid ... starttime ...`. `comm` may contain
/// spaces and parentheses, so the fields after it start at the last `)`.
fn parse_stat(stat: &str) -> Option<Stat> {
    let after_comm = &stat[stat.rfind(')')? + 1..];
    let mut fields = after_comm.split_ascii_whitespace();
    // Field 3 is the state; field 22 is the start time.
    let state = fields.next()?.chars().next()?;
    let start_time = fields.nth(22 - 4)?.parse().ok()?;
    Some(Stat { state, start_time })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_time_is_found_after_a_command_name_with_parentheses() {
        let stat = "4242 (a) b (c)) S 1 4242 4242 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 987654 1000000 200 18446744073709551615";

        let stat = parse_stat(stat).unwrap();

        assert_eq!(stat.state, 'S');
        assert_eq!(stat.start_time, 987_654);
    }

    #[test]
    fn this_process_is_running_and_a_different_start_time_is_not() {
        let me = ProcessIdentity::current().unwrap();
        assert!(me.is_running());

        let reused = ProcessIdentity {
            start_time: me.start_time + 1,
            ..me.clone()
        };
        assert!(!reused.is_running());

        let other_boot = ProcessIdentity {
            boot_id: "00000000-0000-0000-0000-000000000000".to_owned(),
            ..me
        };
        assert!(!other_boot.is_running());
    }
}
