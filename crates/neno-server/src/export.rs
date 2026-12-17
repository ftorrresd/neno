//! `neno-server session export`: a Session's saved screen as plain terminal
//! output.
//!
//! It reads the snapshot and journal in the Session's state directory (see
//! [`crate::saved`]), so it works whether the worker runs or not, and
//! prints the main screen and its scrollback as bytes that recreate them in
//! an empty terminal of the Session's size. A newer Release that can't read
//! this Release's snapshots asks this binary for them that way (ADR 0009):
//! with `--output FILE`, the bytes go to the file and the size, generation
//! and sequence are printed as JSON.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::ExitCode;

use neno_vt::TerminalOptions;

use crate::layout::Layout;
use crate::record::SessionId;
use crate::saved::{self, journal::JournalEnd};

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
