//! Shell integration (ADR 0007): how a Session's shell is started so that
//! it reads the user's own start-up files and then reports to the worker at
//! each prompt, without any of the user's files being edited.
//!
//! bash and zsh have an integration; any other shell starts plainly. Their
//! files live in the Session's state directory (0700), under `shell/`:
//!
//! - `reports`: a FIFO, the private channel from the shell to the worker.
//!   The worker holds it open for reading and writing, so it never sees an
//!   end of file and a writer never blocks on opening it.
//! - bash: `neno.bash`, the script bash reads through `ENV`: a generated
//!   header that names the files here, then [`BASH_SCRIPT`], which gives a
//!   Local Host Session's `ENV` back from `NENO_ENV`, and its `PATH` from
//!   `NENO_PATH` once `/etc/profile` ran. And
//!   `bash_history`, the Session's own history, in bash's format. The shell
//!   appends each prompt's new commands (`history -a`) before it reports;
//!   on the report the worker appends the same bytes to the user's history
//!   file. And `copied`, a FIFO only the shell holds open, while it waits:
//!   once the worker has copied the history of a report that asks
//!   (`ack=N`), it writes `N` and a newline there, so the rest of
//!   `PROMPT_COMMAND` (a profile's `history -n`, say) finds the user's
//!   history file as bash expects it. The worker opens it without
//!   blocking, so an answer nobody waits for is dropped, and the shell
//!   skips answers to earlier reports.
//! - zsh: `zsh/.zshenv`, the first file zsh reads from `ZDOTDIR`: a
//!   generated header, then [`ZSH_SCRIPT`], which gives `ZDOTDIR` back to
//!   the user's files: unset, or the one a Local Host Session's environment
//!   had, which the worker passes as `NENO_ZDOTDIR`
//!   ([`super::shell::LoginShell::inject`]). `entries`, a second FIFO,
//!   through which zsh's own history writer (`fc -AI`) hands over the
//!   commands entered since the last prompt that zsh hasn't written to the
//!   user's history file, in zsh's format, each prompt's ended by a NUL:
//!   all of them when the user's zsh writes its history file only on exit
//!   or not at all, and otherwise those it put off writing because another
//!   shell held the file's lock (zsh never waits for it at a command). And
//!   `zsh_history`, the Session's own history: the worker appends those
//!   commands to it (and, if zsh would have saved them, to the user's
//!   history file), or, when zsh wrote the user's history file itself at
//!   this command, the bytes zsh wrote for this shell's command
//!   (`histsource` and its neighbours below). A fresh shell in the Session
//!   (Recovery) reads it back. Either way the commands are in it before the
//!   prompt counts.
//!
//! The Session's history files are deleted with the rest of its state when
//! the Session Ends.
//!
//! # Prompt reports
//!
//! Before each prompt the shell's hook opens `reports`, writes one record
//! and closes it again; it never forks. A record is a list of `key=value`
//! fields, each ended by a NUL byte, and the record is ended by one more
//! NUL (an empty field). Values are bytes and may hold anything but NUL,
//! which no path or shell variable can. Keys:
//!
//! - `shell`: which integration reports (`bash` or `zsh`).
//! - `pid`: the shell's PID (`$$`); reports from any other PID are ignored.
//! - `status`: the exit status the prompt sees (`$?`).
//! - `cwd`: the working directory as the shell names it (`$PWD`), with any
//!   symbolic links the user went through.
//! - `histfile`: the user's history file, to which the worker appends the
//!   commands the shell handed over for the Session's history; empty if
//!   none. bash: `$HISTFILE`. zsh: `$HISTFILE` unless zsh writes none
//!   (it would write the commands handed over on exit, or put them off).
//! - `ack`: a number (above 0) if the shell waits on `copied` (bash) for
//!   the worker to have copied the history; the answer repeats it.
//! - zsh only, when zsh wrote the command to the user's history file
//!   itself: `histsource` (that file), `histinode` (its inode),
//!   `histfrom` and `histto` (the bytes it covered, while zsh wrote only
//!   this shell's command), and `histlast` (`1`: take only the last
//!   command in those bytes, which may hold other shells' commands too).
//!   The worker takes them only if no entries came through `entries` for
//!   this prompt.
//! - `handover`: `1` (zsh) if the shell handed this prompt's entries over
//!   through `entries` and ended them with a NUL.
//!
//! Readers ignore keys they don't know, so later Releases and other shells
//! may add some. One record is one prompt: the worker counts them, which is
//! how a Recipe runner sees that a command it typed has returned to the
//! prompt.
//!
//! Whether the shell waits at its prompt now (`PromptState::at_prompt`, for
//! "Terminate session"'s confirmation) is worked out when the Session is
//! described: it reported a prompt, and none of its jobs or subshells is
//! the terminal's foreground process group.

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

/// The zsh script, after its generated header.
const ZSH_SCRIPT: &str = include_str!("neno.zsh");

/// The directory, inside the Session's state directory, that holds the
/// integration's files.
const DIR: &str = "shell";

/// The script's name inside [`DIR`].
const BASH_FILE: &str = "neno.bash";

/// The FIFO's name inside [`DIR`].
const REPORTS: &str = "reports";

/// The Session's own bash history, inside [`DIR`].
const BASH_HISTORY: &str = "bash_history";

/// The FIFO the worker tells bash through that it copied the history,
/// inside [`DIR`].
const COPIED: &str = "copied";

/// zsh's `ZDOTDIR` inside [`DIR`]: it holds only `.zshenv`.
const ZDOTDIR: &str = "zsh";

/// The FIFO zsh hands its new history entries over through, inside [`DIR`].
const ENTRIES: &str = "entries";

/// The Session's own zsh history, inside [`DIR`].
const ZSH_HISTORY: &str = "zsh_history";

/// The most bytes of the user's history file the worker copies for one
/// command zsh wrote there.
const MAX_COPY: u64 = 1024 * 1024;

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
    /// Variables of a Local Host Client's that the integration gives back
    /// to the shell from `NENO_<name>` (see
    /// [`super::shell::LoginShell::inject`]).
    pub hands_back: &'static [&'static str],
}

/// The worker's end of a shell's integration.
pub struct Integration {
    /// The FIFO the shell reports through.
    reports: pipe::Receiver,
    /// Bytes of a record not yet ended.
    pending: Vec<u8>,
    /// The Session's own history file.
    history: History,
}

/// The Session's own history, kept the way each shell needs.
enum History {
    Bash(SessionHistory),
    Zsh(ZshHistory),
}

/// The Session's own bash history file, how much of it the user's
/// history file has been given, and the FIFO that tells the shell so.
struct SessionHistory {
    path: PathBuf,
    copied: u64,
    acks: PathBuf,
}

/// The Session's own zsh history file, and the FIFO zsh hands new entries
/// over through.
struct ZshHistory {
    path: PathBuf,
    entries: pipe::Receiver,
    /// Entries read from the FIFO and not yet added to the files.
    new: Vec<u8>,
}

/// Prepares the integration for `shell` in a Session's state directory:
/// how to start the shell, and the worker's end. `None` if neno has no
/// integration for that shell, or the files can't be made.
pub fn prepare(session_dir: &Path, shell: &Path) -> Option<(Injection, Integration)> {
    let name = shell.file_name()?;
    let prepared = if name == "bash" {
        prepare_bash(session_dir, &session_dir.join(DIR))
    } else if name == "zsh" {
        prepare_zsh(session_dir, &session_dir.join(DIR))
    } else {
        return None;
    };
    match prepared {
        Ok(prepared) => Some(prepared),
        Err(error) => {
            log(format_args!(
                "starting {} without neno's shell integration: {error}",
                name.to_string_lossy()
            ));
            None
        }
    }
}

/// Makes a new FIFO, only for this user, in place of anything there.
fn make_fifo(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    rustix::fs::mkfifoat(CWD, path, Mode::RUSR | Mode::WUSR)?;
    Ok(())
}

/// Makes a new FIFO, only for this user, and opens it for reading (and
/// writing, so that it never reports an end of file).
fn open_fifo(path: &Path) -> io::Result<pipe::Receiver> {
    make_fifo(path)?;
    pipe::OpenOptions::new()
        .read_write(true)
        .open_receiver(path)
}

fn prepare_bash(session_dir: &Path, dir: &Path) -> io::Result<(Injection, Integration)> {
    ensure_private_dir(dir)?;
    let reports = dir.join(REPORTS);
    let receiver = open_fifo(&reports)?;
    // The worker never holds it open: what nobody waits for is dropped.
    let acks = dir.join(COPIED);
    make_fifo(&acks)?;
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
    assign(&mut text, "__neno_copied", acks.as_os_str());
    assign(&mut text, "__neno_session_dir", session_dir.as_os_str());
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
            hands_back: &["ENV", "PATH"],
        },
        Integration {
            reports: receiver,
            pending: Vec::new(),
            history: History::Bash(SessionHistory::open(history, acks)),
        },
    ))
}

/// zsh reads `$ZDOTDIR/.zshenv` right after the system's zshenv, and looks
/// `ZDOTDIR` up again for each later start-up file. So `ZDOTDIR` names a
/// directory holding only neno's `.zshenv`, which unsets it again.
fn prepare_zsh(session_dir: &Path, dir: &Path) -> io::Result<(Injection, Integration)> {
    ensure_private_dir(dir)?;
    let zdotdir = dir.join(ZDOTDIR);
    ensure_private_dir(&zdotdir)?;
    let reports = dir.join(REPORTS);
    let receiver = open_fifo(&reports)?;
    let entries = dir.join(ENTRIES);
    let entries_receiver = open_fifo(&entries)?;
    let history = dir.join(ZSH_HISTORY);
    let mut text = b"# Written by neno-server for this Session.\n".to_vec();
    assign(&mut text, "__neno_reports", reports.as_os_str());
    assign(&mut text, "__neno_entries", entries.as_os_str());
    assign(&mut text, "__neno_history", history.as_os_str());
    assign(&mut text, "__neno_session_dir", session_dir.as_os_str());
    assign(
        &mut text,
        "__neno_server",
        std::env::current_exe()?.as_os_str(),
    );
    text.extend_from_slice(ZSH_SCRIPT.as_bytes());
    write_atomically(&zdotdir, ".zshenv", &text)?;
    Ok((
        Injection {
            args: Vec::new(),
            env: vec![("ZDOTDIR".to_owned(), zdotdir.into_os_string())],
            hands_back: &["ZDOTDIR"],
        },
        Integration {
            reports: receiver,
            pending: Vec::new(),
            history: History::Zsh(ZshHistory {
                path: history,
                entries: entries_receiver,
                new: Vec::new(),
            }),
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
    /// The user's history file the commands the shell handed over go to,
    /// if any.
    pub histfile: Option<PathBuf>,
    /// Where zsh wrote this shell's command in the user's history file.
    pub written: Option<Written>,
    /// What to answer on `copied` once the history is copied, if the shell
    /// waits for that.
    pub ack: Option<u64>,
    /// Whether the entries zsh handed over for this prompt end with a NUL
    /// (`handover=1`). Hooks of earlier Releases, which a shell keeps
    /// after its Session Moves, end them with nothing.
    pub handover: bool,
}

/// Bytes zsh wrote to the user's history file for this shell's command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    /// The history file, by absolute name.
    pub file: PathBuf,
    /// Its inode, so that a file rewritten since is left alone.
    pub inode: u64,
    /// The bytes, `from..to`.
    pub from: u64,
    pub to: u64,
    /// Whether only the last entry in them is this shell's.
    pub last_only: bool,
}

impl PromptReport {
    /// Reads one record (without its final NUL). `None` if it lacks a
    /// field every report has.
    fn parse(record: &[u8]) -> Option<PromptReport> {
        let (mut shell, mut pid, mut status, mut cwd, mut histfile) =
            (None, None, None, None, None);
        let (mut source, mut inode, mut from, mut to, mut last_only) =
            (None, None, None, None, false);
        let (mut ack, mut handover) = (None, false);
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
                b"histsource" => source = path(),
                b"histinode" => inode = number(),
                b"histfrom" => from = number(),
                b"histto" => to = number(),
                b"histlast" => last_only = value == b"1",
                b"ack" => ack = number().and_then(|n: i64| u64::try_from(n).ok()),
                b"handover" => handover = value == b"1",
                _ => {}
            }
        }
        let written = match (source, inode, from, to) {
            (Some(file), Some(inode), Some(from), Some(to)) if from < to => {
                let [inode, from, to] = [inode, from, to].map(|n: i64| u64::try_from(n).ok());
                Some(Written {
                    file,
                    inode: inode?,
                    from: from?,
                    to: to?,
                    last_only,
                })
            }
            _ => None,
        };
        Some(PromptReport {
            shell: shell?,
            pid: pid.and_then(|pid: i64| u32::try_from(pid).ok())?,
            exit_status: status.and_then(|status: i64| i32::try_from(status).ok())?,
            cwd,
            histfile,
            written,
            ack,
            handover,
        })
    }
}

impl Integration {
    /// Waits until the shell has written something.
    pub async fn readable(&self) -> io::Result<()> {
        match &self.history {
            History::Bash(_) => self.reports.readable().await,
            History::Zsh(zsh) => tokio::select! {
                ready = self.reports.readable() => ready,
                ready = zsh.entries.readable() => ready,
            },
        }
    }

    /// Reads what the shell wrote, and returns the reports it completes.
    fn read(&mut self) -> Vec<PromptReport> {
        drain(&self.reports, &mut self.pending, "reports");
        // After the reports: the shell hands entries over before it
        // reports, so every report read has its entries in the FIFO now.
        if let History::Zsh(zsh) = &mut self.history {
            drain(&zsh.entries, &mut zsh.new, "history entries");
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

/// Reads everything a FIFO holds now.
fn drain(fifo: &pipe::Receiver, into: &mut Vec<u8>, what: &str) {
    let mut buf = [0u8; 4096];
    loop {
        match fifo.try_read(&mut buf) {
            Ok(n) => into.extend_from_slice(&buf[..n]),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) => {
                log(format_args!("reading the shell's {what} failed: {error}"));
                break;
            }
        }
    }
}

impl History {
    /// Adds the commands of the prompt `report` reports to the Session's
    /// history and, if the report names one, to the user's history file.
    fn record(&mut self, report: &PromptReport) -> io::Result<()> {
        match self {
            History::Bash(bash) => {
                let copied = bash.copy_new(report.histfile.as_deref(), report.cwd.as_deref());
                if let Some(ack) = report.ack {
                    bash.acknowledge(ack);
                }
                copied
            }
            History::Zsh(zsh) => zsh.record(report),
        }
    }
}

impl SessionHistory {
    /// Starts from the end of what the file holds already.
    fn open(path: PathBuf, acks: PathBuf) -> SessionHistory {
        let copied = std::fs::metadata(&path).map_or(0, |meta| meta.len());
        SessionHistory { path, copied, acks }
    }

    /// Tells the shell, if it waits, that its history was copied (or that
    /// copying failed: it waits no longer either way).
    fn acknowledge(&self, ack: u64) {
        use rustix::fs::OFlags;
        // Without a reader the open fails (ENXIO): nobody waits.
        let Ok(fifo) = rustix::fs::open(
            &self.acks,
            OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        ) else {
            return;
        };
        let _ = rustix::io::write(&fifo, format!("{ack}\n").as_bytes());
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
        append(&histfile, &new)
    }
}

impl ZshHistory {
    /// Adds the entries zsh handed over, or the bytes it wrote to the
    /// user's history file for this shell, to the Session's history; the
    /// entries also go to the user's history file if the report names it.
    fn record(&mut self, report: &PromptReport) -> io::Result<()> {
        let mut new = take_entries(&mut self.new, report.handover);
        if let Some(histfile) = &report.histfile
            && !new.is_empty()
        {
            let histfile = match &report.cwd {
                Some(cwd) if histfile.is_relative() => cwd.join(histfile),
                _ => histfile.to_owned(),
            };
            append(&histfile, &new)?;
        }
        // zsh writes every command it hasn't written yet at once: if it
        // left any to the hook, it wrote none at this prompt, and whatever
        // went into the user's file meanwhile is another shell's.
        if new.is_empty()
            && let Some(written) = &report.written
        {
            new = written.read()?;
        }
        if new.is_empty() {
            return Ok(());
        }
        append(&self.path, &new)
    }
}

/// The entries zsh handed over for one prompt, out of those read: up to
/// the NUL that ends them, or all there are if the hook ends them with
/// nothing.
fn take_entries(read: &mut Vec<u8>, handover: bool) -> Vec<u8> {
    match read.iter().position(|&b| b == 0) {
        Some(end) if handover => {
            let mut entries: Vec<u8> = read.drain(..=end).collect();
            entries.pop();
            entries
        }
        _ => std::mem::take(read),
    }
}

impl Written {
    /// The entries zsh wrote: the whole range, or its last entry. Nothing
    /// if the file is no longer the one zsh wrote to, or too short.
    fn read(&self) -> io::Result<Vec<u8>> {
        let mut file = File::open(&self.file)?;
        let meta = file.metadata()?;
        if std::os::unix::fs::MetadataExt::ino(&meta) != self.inode
            || meta.len() < self.to
            || self.to - self.from > MAX_COPY
        {
            return Ok(Vec::new());
        }
        file.seek(SeekFrom::Start(self.from))?;
        let mut bytes = Vec::new();
        file.take(self.to - self.from).read_to_end(&mut bytes)?;
        if !bytes.ends_with(b"\n") {
            return Ok(Vec::new());
        }
        if self.last_only {
            let start = last_entry(&bytes);
            bytes.drain(..start);
        }
        Ok(bytes)
    }
}

/// Where the last entry of zsh history lines starts. An entry goes on to
/// the next line while its line ends with a backslash, as zsh reads them.
fn last_entry(lines: &[u8]) -> usize {
    let body = &lines[..lines.len().saturating_sub(1)];
    let mut end = body.len();
    while let Some(newline) = body[..end].iter().rposition(|&b| b == b'\n') {
        if newline == 0 || body[newline - 1] != b'\\' {
            return newline + 1;
        }
        end = newline;
    }
    0
}

/// Appends bytes to a history file, creating it (0600) if needed.
fn append(path: &Path, bytes: &[u8]) -> io::Result<()> {
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?
        .write_all(bytes)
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
            if let Err(error) = integration.history.record(report) {
                log(format_args!(
                    "cannot add to the Session's or the user's history: {error}"
                ));
            }
        }
        if !reports.is_empty() {
            // The shell and the worker added to the Session's history.
            self.saving.others_changed();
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
            // Worked out when asked ([`SessionState::describe`]).
            at_prompt: false,
        });
        self.prompt_for_runner(report.exit_status);
        if let Some(cwd) = report.cwd.filter(|cwd| cwd.is_absolute()) {
            self.shell_reported_cwd(&cwd);
            if self.record.cwd.as_ref() != Some(&cwd) {
                self.record.cwd = Some(cwd);
                self.save_record();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_read_whatever_its_paths_hold() {
        let record = b"shell=bash\0pid=42\0status=130\0cwd=/a\nb=c\0histfile=\0ack=12\0future=x";
        assert_eq!(
            PromptReport::parse(record),
            Some(PromptReport {
                shell: "bash".to_owned(),
                pid: 42,
                exit_status: 130,
                cwd: Some(PathBuf::from("/a\nb=c")),
                histfile: None,
                written: None,
                ack: Some(12),
                handover: false,
            })
        );
        assert_eq!(PromptReport::parse(b"shell=bash\0pid=42\0cwd=/"), None);
    }

    #[test]
    fn a_zsh_record_says_where_zsh_wrote_the_command() {
        let record = b"shell=zsh\0pid=7\0status=0\0cwd=/\0histfile=\0histsource=/h/.zsh_history\0\
            histinode=99\0histfrom=10\0histto=30\0histlast=1";
        let report = PromptReport::parse(record).unwrap();
        assert_eq!(
            report.written,
            Some(Written {
                file: PathBuf::from("/h/.zsh_history"),
                inode: 99,
                from: 10,
                to: 30,
                last_only: true,
            })
        );
        // Nothing written, or not all of it said.
        for record in [
            &b"shell=zsh\0pid=7\0status=0\0histsource=/h\0histinode=9\0histfrom=3\0histto=3"[..],
            b"shell=zsh\0pid=7\0status=0\0histsource=/h\0histinode=9\0histfrom=\0histto=",
            b"shell=zsh\0pid=7\0status=0\0histsource=\0histinode=9\0histfrom=1\0histto=3",
        ] {
            assert_eq!(PromptReport::parse(record).unwrap().written, None);
        }
    }

    #[test]
    fn each_prompt_takes_only_the_entries_handed_over_for_it() {
        // Two prompts' entries, read at once.
        let mut read = b"echo one\n\0\0echo two\necho three\n\0".to_vec();
        assert_eq!(take_entries(&mut read, true), b"echo one\n");
        assert_eq!(take_entries(&mut read, true), b"");
        assert_eq!(take_entries(&mut read, true), b"echo two\necho three\n");
        assert_eq!(take_entries(&mut read, true), b"");
        // An earlier Release's hook: everything read so far.
        let mut read = b"echo one\necho two\n".to_vec();
        assert_eq!(take_entries(&mut read, false), b"echo one\necho two\n");
        assert!(read.is_empty());
    }

    #[test]
    fn the_last_entry_takes_in_its_continued_lines() {
        assert_eq!(last_entry(b"one\n"), 0);
        assert_eq!(last_entry(b"one\ntwo\n"), 4);
        assert_eq!(last_entry(b"one\nfor i\\\ndo\\\ndone\n"), 4);
        assert_eq!(last_entry(b"a\\\nb\n"), 0);
        assert_eq!(last_entry(b": 1:0;x\n: 2:0;y\\\nz\n"), 8);
    }
}
