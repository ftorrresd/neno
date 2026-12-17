//! Saving the Session's screen while it runs (see [`crate::saved`] for the
//! files).
//!
//! - Every event goes to the current journal as it is published, in one
//!   write. The journal is synced at most a second after a record was
//!   written.
//! - At most [`SavingOptions::snapshot_interval`] (30 s) after the first
//!   event since the last snapshot, a new snapshot is taken. An idle Session
//!   has nothing armed and writes nothing.
//! - Taking a snapshot after event `S`: encode the terminal (on the event
//!   loop), start `journal.<G>.<S>` for the events that follow, then, on a
//!   blocking thread: sync the old journal, write the snapshot to a
//!   temporary file, sync it, rename it to `snapshot.<G>.<S>`, sync the
//!   directory, and only then delete the older snapshot and the journals it
//!   covered. A crash at any point leaves a readable chain: the old
//!   snapshot, the old journal up to `S`, and the new journal after it.
//! - Storage quota: the Session's directory may hold at most
//!   [`SavingOptions::storage_quota`] bytes. Past half of it, a snapshot is
//!   taken at once (it replaces the journal, and the other half leaves room
//!   for it next to the old one until it is committed). A record that would
//!   go past the quota is not written: saving stops, and resumes with the
//!   next snapshot that fits.
//!
//! File I/O that waits for the disk (syncs, snapshots) runs on tokio's
//! blocking threads, one job at a time, so the PTY and attachers never wait
//! for it.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use neno_proto::Body;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::{SessionState, Size, log, sleep_until_or_never};
use crate::record::{SessionId, write_atomically};
use crate::release::ReleaseIdentity;
use crate::saved::journal::{
    JOURNAL_FORMAT, JournalEvent, JournalHeader, JournalWriter, encode_record,
};
use crate::saved::snapshot::{SNAPSHOT_FORMAT, SnapshotHeader, encode_snapshot_file};
use crate::saved::{Position, SavedFiles, journal_name, snapshot_name};

/// How long after a record was written the journal is synced at the latest.
const SYNC_DELAY: Duration = Duration::from_secs(1);

/// The default for [`SavingOptions::storage_quota`]: 100 MiB.
pub(crate) const DEFAULT_STORAGE_QUOTA: u64 = 100 * 1024 * 1024;

/// The default for [`SavingOptions::snapshot_interval`]: 30 s.
pub(crate) const DEFAULT_SNAPSHOT_INTERVAL: Duration = Duration::from_secs(30);

/// How a worker saves its Session.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SavingOptions {
    /// The most bytes the Session's directory may hold.
    pub storage_quota: u64,
    /// How often, at most, a changing screen is snapshotted.
    pub snapshot_interval: Duration,
}

impl Default for SavingOptions {
    fn default() -> SavingOptions {
        SavingOptions {
            storage_quota: DEFAULT_STORAGE_QUOTA,
            snapshot_interval: DEFAULT_SNAPSHOT_INTERVAL,
        }
    }
}

/// The worker's side of the saved screen.
pub(super) struct Saving {
    dir: PathBuf,
    session: SessionId,
    options: SavingOptions,
    /// Where events go: `None` while saving is stopped.
    journal: Option<JournalWriter>,
    /// The name of the current journal: the last event before its records.
    journal_start: Position,
    /// Whether the directory entry of the current journal was synced.
    journal_entry_synced: bool,
    /// The last event a snapshot was taken after, committed or not.
    snapshot: Option<Position>,
    /// Bytes in the Session's directory besides the current journal, as
    /// last measured.
    other_bytes: u64,
    /// When the next snapshot is due, if the screen changed.
    snapshot_at: Option<Instant>,
    /// When the journal must be synced, if a record was written.
    sync_at: Option<Instant>,
    /// The I/O running on a blocking thread.
    job: Option<JoinHandle<JobDone>>,
}

/// What a blocking job did.
pub(super) enum JobDone {
    /// The journal was synced.
    Synced(io::Result<()>),
    /// A snapshot was committed and what it covers retired; the bytes now
    /// in the directory besides the current journal.
    Snapshot(Position, io::Result<u64>),
}

/// What the event loop is to do next for saving.
pub(super) enum Work {
    Snapshot,
    Sync,
    Done(JobDone),
}

impl Saving {
    /// Starts the Session's first journal, at the start of `generation`.
    pub(super) fn start(
        dir: &Path,
        session: &SessionId,
        options: SavingOptions,
        generation: u64,
        size: Size,
    ) -> io::Result<Saving> {
        let start = Position {
            generation,
            sequence: 0,
        };
        let mut saving = Saving {
            dir: dir.to_owned(),
            session: session.clone(),
            options,
            journal: None,
            journal_start: start,
            journal_entry_synced: false,
            snapshot: None,
            other_bytes: 0,
            snapshot_at: None,
            sync_at: None,
            job: None,
        };
        saving.journal = Some(saving.new_journal(start, size)?);
        Ok(saving)
    }

    fn new_journal(&self, start: Position, size: Size) -> io::Result<JournalWriter> {
        let header = JournalHeader {
            format: JOURNAL_FORMAT,
            session_id: self.session.as_str().to_owned(),
            release_id: ReleaseIdentity::current().release_id.to_owned(),
            generation: start.generation,
            sequence: start.sequence,
            cols: size.cols,
            rows: size.rows,
            created_at: now(),
        };
        JournalWriter::create(
            &self.dir,
            &journal_name(start.generation, start.sequence),
            &header,
        )
    }

    /// Waits for the next thing to do: a finished job, or a snapshot or
    /// sync that is due (only while no job runs).
    pub(super) async fn next(&mut self) -> Work {
        let (snapshot_at, sync_at) = match self.job {
            Some(_) => (None, None),
            None => (self.snapshot_at, self.sync_at),
        };
        let job = &mut self.job;
        tokio::select! {
            biased;
            done = async { job.as_mut().expect("a job").await }, if job.is_some() => {
                *job = None;
                Work::Done(done.unwrap_or_else(|error| {
                    JobDone::Synced(Err(io::Error::other(error)))
                }))
            }
            () = sleep_until_or_never(snapshot_at) => Work::Snapshot,
            () = sleep_until_or_never(sync_at) => Work::Sync,
        }
    }

    /// Waits for the running job, before the Session's directory goes.
    pub(super) async fn finish(&mut self) {
        if let Some(job) = self.job.take() {
            let _ = job.await;
        }
        self.journal = None;
    }

    /// Syncs the journal on a blocking thread.
    fn sync(&mut self) {
        self.sync_at = None;
        let Some(journal) = &self.journal else {
            return;
        };
        let file = match journal.file().try_clone() {
            Ok(file) => file,
            Err(error) => return log(format_args!("cannot sync the journal: {error}")),
        };
        let dir = (!self.journal_entry_synced).then(|| self.dir.clone());
        self.journal_entry_synced = true;
        self.job = Some(tokio::task::spawn_blocking(move || {
            JobDone::Synced(sync_journal(&file, dir.as_deref()))
        }));
    }

    /// Writes the snapshot `data` of the terminal after event `position`,
    /// of `size`, on a blocking thread, after starting the journal for the
    /// events that follow.
    fn save_snapshot(&mut self, position: Position, size: Size, data: Vec<u8>) {
        let old_journal = if self.journal_start == position && self.journal.is_some() {
            None
        } else {
            match self.new_journal(position, size) {
                Ok(journal) => {
                    self.journal_start = position;
                    self.journal_entry_synced = false;
                    self.journal.replace(journal)
                }
                Err(error) => {
                    return log(format_args!("cannot start a new journal: {error}"));
                }
            }
        };
        self.snapshot = Some(position);
        let header = SnapshotHeader {
            format: SNAPSHOT_FORMAT,
            session_id: self.session.as_str().to_owned(),
            release_id: ReleaseIdentity::current().release_id.to_owned(),
            snapshot_format: neno_vt::snapshot_format().to_owned(),
            generation: position.generation,
            sequence: position.sequence,
            cols: size.cols,
            rows: size.rows,
            compression: String::new(),
            len: 0,
            compressed_len: 0,
            crc32: 0,
            created_at: now(),
        };
        let dir = self.dir.clone();
        self.job = Some(tokio::task::spawn_blocking(move || {
            let result = write_snapshot(&dir, header, &data, old_journal.as_ref());
            JobDone::Snapshot(position, result)
        }));
    }

    /// Takes in a finished job's result.
    fn done(&mut self, done: JobDone) {
        match done {
            JobDone::Synced(Ok(())) => {}
            JobDone::Synced(Err(error)) => log(format_args!("cannot sync the journal: {error}")),
            JobDone::Snapshot(position, Ok(other_bytes)) => {
                self.other_bytes = other_bytes;
                if self.journal_start == position {
                    self.journal_entry_synced = true;
                }
            }
            JobDone::Snapshot(position, Err(error)) => log(format_args!(
                "cannot save a snapshot after event {}: {error}",
                position.sequence
            )),
        }
    }

    /// Writes a record to the journal, and arms the sync and the snapshot.
    fn append(&mut self, record: &[u8]) {
        let Some(journal) = self.journal.as_mut() else {
            return;
        };
        if let Err(error) = journal.append(record) {
            log(format_args!("cannot write the journal: {error}"));
            self.journal = None;
            return;
        }
        let now = Instant::now();
        self.sync_at.get_or_insert(now + SYNC_DELAY);
        self.snapshot_at
            .get_or_insert(now + self.options.snapshot_interval);
    }
}

impl SessionState {
    /// Saves an event that was just published.
    pub(super) fn save_event(&mut self, body: &Body) {
        let event = match body {
            Body::Output(output) => JournalEvent::Output(&output.data),
            Body::Resized(resized) => JournalEvent::Resize {
                cols: resized.cols as u16,
                rows: resized.rows as u16,
            },
            _ => return,
        };
        let record = encode_record(self.generation, self.sequence, event);
        self.saving.append(&record);
    }

    /// Does what [`Saving::next`] asked for.
    pub(super) fn do_saving(&mut self, work: Work) {
        match work {
            Work::Done(done) => self.saving.done(done),
            Work::Sync => self.saving.sync(),
            Work::Snapshot => self.take_snapshot(),
        }
    }

    /// Snapshots the terminal, unless nothing happened since the last one.
    fn take_snapshot(&mut self) {
        self.saving.snapshot_at = None;
        let position = Position {
            generation: self.generation,
            sequence: self.sequence,
        };
        if self.saving.snapshot == Some(position) {
            return;
        }
        match self.terminal.snapshot() {
            Ok(data) => self.saving.save_snapshot(position, self.size, data),
            Err(error) => log(format_args!("cannot take a snapshot: {error}")),
        }
    }
}

/// Syncs a journal's data, and the directory entry of a new one.
fn sync_journal(file: &File, dir: Option<&Path>) -> io::Result<()> {
    file.sync_data()?;
    if let Some(dir) = dir {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Commits a snapshot and retires what it covers. Returns the bytes left in
/// the directory besides the journal after the snapshot.
fn write_snapshot(
    dir: &Path,
    header: SnapshotHeader,
    data: &[u8],
    old_journal: Option<&JournalWriter>,
) -> io::Result<u64> {
    let position = Position {
        generation: header.generation,
        sequence: header.sequence,
    };
    if let Some(journal) = old_journal {
        journal.file().sync_data()?;
    }
    let bytes = encode_snapshot_file(header, data);
    // Syncs the new journal's directory entry too.
    write_atomically(
        dir,
        &snapshot_name(position.generation, position.sequence),
        &bytes,
    )?;
    retire(dir, position)
}

/// Deletes the snapshots and journals older than the snapshot after
/// `position`, and leftovers of snapshots that were never committed.
/// Returns the bytes left besides the journal after `position`.
fn retire(dir: &Path, position: Position) -> io::Result<u64> {
    let files = SavedFiles::list(dir)?;
    for old in files.snapshots.iter().filter(|old| **old < position) {
        remove(&dir.join(snapshot_name(old.generation, old.sequence)));
    }
    for old in files.journals.iter().filter(|old| **old < position) {
        remove(&dir.join(journal_name(old.generation, old.sequence)));
    }
    for leftover in &files.leftovers {
        remove(&dir.join(leftover));
    }
    let journal = journal_name(position.generation, position.sequence);
    let mut bytes = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_str() != Some(&journal) {
            bytes += entry.metadata().map(|meta| meta.len()).unwrap_or(0);
        }
    }
    Ok(bytes)
}

fn remove(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        log(format_args!("cannot delete {}: {error}", path.display()));
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
