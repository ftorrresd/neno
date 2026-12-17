//! Shell integration (ADR 0007): how a Session's shell is started so that
//! it reads the user's own start-up files and then reports to the worker at
//! each prompt, without any of the user's files being edited.
//!
//! Only bash has an integration so far. Its files live in the Session's
//! state directory (0700), under `shell/`:
//!
//! - `neno.bash`: the script bash reads through `ENV`: a generated header
//!   that names the files below, then [`BASH_SCRIPT`].
//! - `reports`: a FIFO, the private channel from the shell to the worker.
//!   The worker holds it open for reading and writing, so it never sees an
//!   end of file and a writer never blocks on opening it.
//! - `bash_history`: the Session's own history, in bash's format. The shell
//!   appends each prompt's new commands (`history -a`) before it reports;
//!   on the report the worker appends the same bytes to the user's history
//!   file. It is deleted with the rest of the Session's state when the
//!   Session Ends.
//!
//! # Prompt reports
//!
//! Before each prompt the shell's hook opens `reports`, writes one record
//! and closes it again; it never forks. A record is a list of `key=value`
//! fields, each ended by a NUL byte, and the record is ended by one more
//! NUL (an empty field). Values are bytes and may hold anything but NUL,
//! which no path or shell variable can. Keys:
//!
//! - `shell`: which integration reports (`bash`).
//! - `pid`: the shell's PID (`$$`); reports from any other PID are ignored.
//! - `status`: the exit status the prompt sees (`$?`).
//! - `cwd`: the working directory as the shell names it (`$PWD`), with any
//!   symbolic links the user went through.
//! - `histfile`: the shell's history file (`$HISTFILE`), empty if unset.
//!
//! Readers ignore keys they don't know, so later Releases and other shells
//! may add some. One record is one prompt: the worker counts them, which is
//! how a Recipe runner sees that a command it typed has returned to the
//! prompt.

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use neno_proto::PromptState;
use rustix::fs::{CWD, Mode};
use tokio::net::unix::pipe;

use super::{SessionState, log};
use crate::layout::ensure_private_dir;
use crate::record::write_atomically;

/// The bash script, after its generated header.
const BASH_SCRIPT: &str = include_str!("neno.bash");

/// The directory, inside the Session's state directory, that holds the
/// integration's files.
const DIR: &str = "shell";

/// The script's name inside [`DIR`].
const BASH_FILE: &str = "neno.bash";

/// The FIFO's name inside [`DIR`].
const REPORTS: &str = "reports";

/// The Session's own bash history, inside [`DIR`].
const BASH_HISTORY: &str = "bash_history";

/// The longest record the worker waits for. A real one holds two paths and
/// a few numbers.
const MAX_RECORD: usize = 64 * 1024;

/// What the worker changes about how the shell starts.
#[derive(Debug)]
pub struct Injection {
    /// Arguments after `argv[0]`.
    pub args: Vec<OsString>,
    /// Variables added to the shell's environment.
    pub env: Vec<(String, OsString)>,
}

/// The worker's end of a shell's integration.
pub struct Integration {
    /// The FIFO the shell reports through.
    reports: pipe::Receiver,
    /// Bytes of a record not yet ended.
    pending: Vec<u8>,
    /// The Session's own history file.
    history: SessionHistory,
}

/// The Session's own history file, and how much of it the user's history
/// file has been given.
struct SessionHistory {
    path: PathBuf,
    copied: u64,
}

/// Prepares the integration for `shell` in a Session's state directory:
/// how to start the shell, and the worker's end. `None` if neno has no
/// integration for that shell, or the files can't be made.
pub fn prepare(session_dir: &Path, shell: &Path) -> Option<(Injection, Integration)> {
    if shell.file_name().is_none_or(|name| name != "bash") {
        return None;
    }
    match prepare_bash(&session_dir.join(DIR)) {
        Ok(prepared) => Some(prepared),
        Err(error) => {
            log(format_args!(
                "starting bash without neno's shell integration: {error}"
            ));
            None
        }
    }
}

fn prepare_bash(dir: &Path) -> io::Result<(Injection, Integration)> {
    ensure_private_dir(dir)?;
    let reports = dir.join(REPORTS);
    match std::fs::remove_file(&reports) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    rustix::fs::mkfifoat(CWD, &reports, Mode::RUSR | Mode::WUSR)?;
    let receiver = pipe::OpenOptions::new()
        .read_write(true)
        .open_receiver(&reports)?;
    let script = dir.join(BASH_FILE);
    // bash expands parameters and command substitutions in ENV.
    if script
        .as_os_str()
        .as_bytes()
        .iter()
        .any(|b| matches!(b, b'$' | b'`' | b'\\'))
    {
        return Err(io::Error::other(format!(
            "{} can't be named in ENV",
            script.display()
        )));
    }
    let history = dir.join(BASH_HISTORY);
    let mut text = b"# Written by neno-server for this Session.\n".to_vec();
    assign(&mut text, "__neno_reports", reports.as_os_str());
    assign(&mut text, "__neno_history", history.as_os_str());
    assign(
        &mut text,
        "__neno_server",
        std::env::current_exe()?.as_os_str(),
    );
    text.extend_from_slice(BASH_SCRIPT.as_bytes());
    write_atomically(dir, BASH_FILE, &text)?;
    Ok((
        Injection {
            args: vec!["--posix".into()],
            env: vec![("ENV".to_owned(), script.into_os_string())],
        },
        Integration {
            reports: receiver,
            pending: Vec::new(),
            history: SessionHistory::open(history),
        },
    ))
}

/// Appends `name='value'` to a shell script, quoted so that nothing in the
/// value is special.
fn assign(script: &mut Vec<u8>, name: &str, value: &OsStr) {
    script.extend_from_slice(name.as_bytes());
    script.extend_from_slice(b"='");
    for &b in value.as_bytes() {
        if b == b'\'' {
            script.extend_from_slice(b"'\\''");
        } else {
            script.push(b);
        }
    }
    script.extend_from_slice(b"'\n");
}

/// One prompt, as the shell reported it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptReport {
    /// Which integration reported.
    pub shell: String,
    /// The shell's PID.
    pub pid: u32,
    /// The exit status the prompt sees.
    pub exit_status: i32,
    /// The working directory as the shell names it, if it said.
    pub cwd: Option<PathBuf>,
    /// The shell's history file, if it has one.
    pub histfile: Option<PathBuf>,
}

impl PromptReport {
    /// Reads one record (without its final NUL). `None` if it lacks a
    /// field every report has.
    fn parse(record: &[u8]) -> Option<PromptReport> {
        let (mut shell, mut pid, mut status, mut cwd, mut histfile) =
            (None, None, None, None, None);
        for field in record.split(|&b| b == 0) {
            let Some(eq) = field.iter().position(|&b| b == b'=') else {
                continue;
            };
            let (key, value) = (&field[..eq], &field[eq + 1..]);
            let path = || {
                Some(PathBuf::from(OsString::from_vec(value.to_vec())))
                    .filter(|p| !p.as_os_str().is_empty())
            };
            let number = || std::str::from_utf8(value).ok()?.parse().ok();
            match key {
                b"shell" => shell = std::str::from_utf8(value).ok().map(str::to_owned),
                b"pid" => pid = number(),
                b"status" => status = number(),
                b"cwd" => cwd = path(),
                b"histfile" => histfile = path(),
                _ => {}
            }
        }
        Some(PromptReport {
            shell: shell?,
            pid: pid.and_then(|pid: i64| u32::try_from(pid).ok())?,
            exit_status: status.and_then(|status: i64| i32::try_from(status).ok())?,
            cwd,
            histfile,
        })
    }
}

impl Integration {
    /// Waits until the shell has written something.
    pub async fn readable(&self) -> io::Result<()> {
        self.reports.readable().await
    }

    /// Reads what the shell wrote, and returns the reports it completes.
    fn read(&mut self) -> Vec<PromptReport> {
        let mut buf = [0u8; 4096];
        loop {
            match self.reports.try_read(&mut buf) {
                Ok(n) => self.pending.extend_from_slice(&buf[..n]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => {
                    log(format_args!("reading the shell's reports failed: {error}"));
                    break;
                }
            }
        }
        let mut reports = Vec::new();
        while let Some(end) = self.pending.windows(2).position(|w| w == [0, 0]) {
            let record: Vec<u8> = self.pending.drain(..end + 2).collect();
            match PromptReport::parse(&record[..end]) {
                Some(report) => reports.push(report),
                None => log(format_args!("ignored a malformed prompt report")),
            }
        }
        if self.pending.len() > MAX_RECORD {
            log(format_args!("dropped an overlong prompt report"));
            self.pending.clear();
        }
        reports
    }
}

impl SessionHistory {
    /// Starts from the end of what the file holds already.
    fn open(path: PathBuf) -> SessionHistory {
        let copied = std::fs::metadata(&path).map_or(0, |meta| meta.len());
        SessionHistory { path, copied }
    }

    /// Appends what the shell added to the Session's history since the last
    /// time to the user's history file, if the shell has one. A relative
    /// one is relative to the shell's directory, as bash takes it.
    fn copy_new(&mut self, histfile: Option<&Path>, cwd: Option<&Path>) -> io::Result<()> {
        let mut file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let len = file.metadata()?.len();
        if len <= self.copied {
            self.copied = len;
            return Ok(());
        }
        file.seek(SeekFrom::Start(self.copied))?;
        let mut new = Vec::new();
        file.take(len - self.copied).read_to_end(&mut new)?;
        self.copied += new.len() as u64;
        let Some(histfile) = histfile else {
            return Ok(());
        };
        let histfile = match cwd {
            Some(cwd) if histfile.is_relative() => cwd.join(histfile),
            _ => histfile.to_owned(),
        };
        OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&histfile)?
            .write_all(&new)
    }
}

/// Waits until the shell has reported, or forever if it has no
/// integration.
pub async fn readable(integration: &Option<Integration>) -> io::Result<()> {
    match integration {
        Some(integration) => integration.readable().await,
        None => std::future::pending().await,
    }
}

impl SessionState {
    /// Takes in what the shell reported.
    pub(super) fn read_prompt_reports(&mut self) {
        let Some(integration) = &mut self.integration else {
            return;
        };
        let shell = self.record.shell.pid;
        let mut reports = integration.read();
        reports.retain(|report| {
            let ours = report.pid == shell;
            if !ours {
                log(format_args!(
                    "ignored a prompt report from PID {}, not the shell",
                    report.pid
                ));
            }
            ours
        });
        for report in &reports {
            // Before the report counts, so whoever sees the prompt also
            // finds its commands in the user's history file.
            let copied = integration
                .history
                .copy_new(report.histfile.as_deref(), report.cwd.as_deref());
            if let Err(error) = copied {
                log(format_args!(
                    "cannot add to the user's history file: {error}"
                ));
            }
        }
        for report in reports {
            self.on_prompt(report);
        }
    }

    /// One prompt: remember how the last command ended and where the shell
    /// is now.
    fn on_prompt(&mut self, report: PromptReport) {
        let prompts = self.prompt.as_ref().map_or(0, |prompt| prompt.prompts) + 1;
        self.prompt = Some(PromptState {
            shell: report.shell,
            prompts,
            exit_status: report.exit_status,
        });
        if let Some(cwd) = report.cwd.filter(|cwd| cwd.is_absolute())
            && self.record.cwd.as_ref() != Some(&cwd)
        {
            self.record.cwd = Some(cwd);
            self.save_record();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_read_whatever_its_paths_hold() {
        let record = b"shell=bash\0pid=42\0status=130\0cwd=/a\nb=c\0histfile=\0future=x";
        assert_eq!(
            PromptReport::parse(record),
            Some(PromptReport {
                shell: "bash".to_owned(),
                pid: 42,
                exit_status: 130,
                cwd: Some(PathBuf::from("/a\nb=c")),
                histfile: None,
            })
        );
        assert_eq!(PromptReport::parse(b"shell=bash\0pid=42\0cwd=/"), None);
    }
}
