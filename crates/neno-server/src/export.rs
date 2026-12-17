//! `neno-server session export`: a Session's saved screen as plain terminal
//! output.
//!
//! It reads the snapshot and journal in the Session's state directory (see
//! [`crate::saved`]), so it works whether the worker runs or not, and
//! prints the main screen and its scrollback as bytes that recreate them in
//! an empty terminal of the Session's size. A newer Release that can't read
//! this Release's snapshots asks this binary for them that way (ADR 0009):
//! with `--output FILE`, the bytes go to the file and the size, generation
//! and sequence are printed as JSON. [`export_with`] is that newer
//! Release's side.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use neno_vt::{Terminal, TerminalOptions};
use serde::Deserialize;

use crate::layout::Layout;
use crate::record::SessionId;
use crate::saved::{self, SavedScreen, journal::JournalEnd};

/// How long another Release's binary may take to export a Session: well
/// within the time a Recovering worker has to report that it is ready.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(5);

/// The most bytes of plain terminal output taken from another Release: as
/// much as a snapshot may hold.
const MAX_EXPORT_LEN: u64 = saved::snapshot::MAX_SNAPSHOT_LEN;

/// The largest width or height taken from another Release's export, as
/// for any Session.
const MAX_CELLS: u16 = 4096;

/// The prefix of the file another Release's export is written to, in the
/// Session's directory while a worker Recovers it.
pub const EXPORT_FILE_PREFIX: &str = ".export-";

/// Runs `neno-server session export`.
pub fn run(session: &str, output: Option<&Path>) -> ExitCode {
    match export(session, output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("neno-server: {message}");
            ExitCode::FAILURE
        }
    }
}

fn export(session: &str, output: Option<&Path>) -> Result<(), String> {
    let session = SessionId::parse(session).map_err(|error| error.to_string())?;
    let layout = Layout::from_env().map_err(|error| error.to_string())?;
    let dir = layout.session_dir(&session);
    if !dir.is_dir() {
        return Err(format!("no Session {session} on this machine"));
    }
    let cannot =
        |error: &dyn std::fmt::Display| format!("cannot export Session {session}: {error}");
    let mut saved = saved::load(&dir, &TerminalOptions::default()).map_err(|e| cannot(&e))?;
    if let JournalEnd::Damaged(reason) = &saved.journal_end {
        eprintln!(
            "neno-server: Session {session}'s journal is damaged ({reason}); \
             the export stops at event {}",
            saved.sequence
        );
    }
    let bytes = saved
        .terminal
        .main_screen_output()
        .map_err(|e| cannot(&e))?;
    let Some(path) = output else {
        let mut stdout = io::stdout().lock();
        return stdout
            .write_all(&bytes)
            .and_then(|()| stdout.flush())
            .map_err(|e| cannot(&e));
    };
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(&bytes))
        .map_err(|e| cannot(&format!("{}: {e}", path.display())))?;
    let (cols, rows) = saved.terminal.size();
    let info = serde_json::json!({
        "session_id": session.as_str(),
        "release_id": saved.release_id,
        "generation": saved.generation,
        "sequence": saved.sequence,
        "cols": cols,
        "rows": rows,
        "journal": match saved.journal_end {
            JournalEnd::Complete => "complete",
            JournalEnd::Incomplete => "incomplete",
            JournalEnd::Damaged(_) => "damaged",
        },
    });
    println!("{info:#}");
    Ok(())
}

/// What `session export --output` prints.
#[derive(Deserialize)]
struct Exported {
    session_id: String,
    release_id: String,
    generation: u64,
    sequence: u64,
    cols: u16,
    rows: u16,
    journal: String,
}

/// Has `binary`, another Release's `neno-server`, export the screen it
/// saved for `session` in `dir`, and returns that screen: an empty terminal
/// of the size the export names with the plain terminal output written to
/// it (side effects off). This is how a Release reads a Session's screen
/// that another Release saved, without understanding that Release's files
/// (ADR 0009). The export is written to a private file in `dir` and
/// deleted. The error says why it failed, for a log.
pub fn export_with(binary: &Path, session: &SessionId, dir: &Path) -> Result<SavedScreen, String> {
    let file = dir.join(format!("{EXPORT_FILE_PREFIX}{}", std::process::id()));
    let result = run_export(binary, session, &file);
    let _ = fs::remove_file(&file);
    result
}

fn run_export(binary: &Path, session: &SessionId, file: &Path) -> Result<SavedScreen, String> {
    // The environment is the worker's own, which is the one Sessions are
    // created with: the same state directory and machine.
    let mut child = Command::new(binary)
        .args(["session", "export", session.as_str(), "--output"])
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("cannot run {}: {error}", binary.display()))?;
    let deadline = Instant::now() + EXPORT_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("it took longer than {EXPORT_TIMEOUT:?}"));
            }
            Err(error) => return Err(error.to_string()),
        }
    };
    if !status.success() {
        return Err(format!("it failed ({status})"));
    }
    let mut printed = Vec::new();
    if let Some(mut stdout) = child.stdout.take() {
        stdout
            .read_to_end(&mut printed)
            .map_err(|error| error.to_string())?;
    }
    let exported: Exported = serde_json::from_slice(&printed)
        .map_err(|error| format!("it printed something else than JSON: {error}"))?;
    let size_ok = |n: u16| (1..=MAX_CELLS).contains(&n);
    if exported.session_id != session.as_str() || !size_ok(exported.cols) || !size_ok(exported.rows)
    {
        return Err(format!(
            "it exported Session {} at {}x{}",
            exported.session_id, exported.cols, exported.rows
        ));
    }
    let mut output = Vec::new();
    fs::File::open(file)
        .and_then(|file| file.take(MAX_EXPORT_LEN + 1).read_to_end(&mut output))
        .map_err(|error| format!("cannot read its output: {error}"))?;
    if output.len() as u64 > MAX_EXPORT_LEN {
        return Err(format!("its output is larger than {MAX_EXPORT_LEN} bytes"));
    }
    let mut terminal =
        Terminal::with_options(exported.cols, exported.rows, &TerminalOptions::default())
            .map_err(|error| error.to_string())?;
    terminal.write(&output);
    Ok(SavedScreen {
        terminal,
        generation: exported.generation,
        sequence: exported.sequence,
        release_id: exported.release_id,
        journal_end: match exported.journal.as_str() {
            "damaged" => JournalEnd::Damaged("its journal is damaged".to_owned()),
            "incomplete" => JournalEnd::Incomplete,
            _ => JournalEnd::Complete,
        },
        passed_over: Vec::new(),
    })
}
