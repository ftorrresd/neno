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
//! - Storage quota: the Session's saved state (every file in its directory
//!   but the worker's log) never takes more than
//!   [`SavingOptions::storage_quota`] bytes. A snapshot is only started if
//!   it fits, uncompressed, next to what is saved, and that room stays
//!   reserved until it is committed. The journal also leaves room for twice
//!   the largest snapshot yet, and past half of the quota a snapshot is
//!   taken at once, to replace it, even while the journal is being synced
//!   (before the first snapshot nothing is kept free for one). A record
//!   that doesn't fit is not written: saving stops, and starts again with
//!   the next snapshot that fits (one is tried at once, then every
//!   interval). The events in between are lost from the saved screen,
//!   which the snapshot makes up for. A quota too small for a snapshot
//!   next to the saved state leaves saving stopped. Files the worker
//!   doesn't write as it saves (the shell's history, `session.json`) are
//!   measured again after each prompt and each change of the record, and
//!   [`OTHERS_ROOM`] stays free for what they gain in between.
//!
//! File I/O that waits for the disk (syncs, snapshots) runs on tokio's
//! blocking threads, one job at a time, so the PTY and attachers never wait
//! for it. A snapshot that is due while the journal is being synced starts
//! at once all the same (its journal rotation happens on the event loop):
//! its job takes over the sync's handle, waits for the sync to end, logs
//! the sync's failure if it failed (as a sync job's own result would be),
//! and only then writes the snapshot.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use neno_proto::Body;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::{SessionState, Size, log, sleep_until_or_never};
use crate::record::{LOG_FILE, SessionId, disk_trace, write_atomically};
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

/// Room kept for a new journal's header when a snapshot is started.
const JOURNAL_HEADER_ROOM: u64 = 1024;

/// Room the journal and snapshots leave free for the files others write
/// between two measurements: the history bash appends before it reports a
/// prompt, the commands typed once saving stopped, and the temporary copy
/// of `session.json` while it is replaced.
const OTHERS_ROOM: u64 = 16 * 1024;

/// How a worker saves its Session.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SavingOptions {
    /// The most bytes the Session's saved state may take.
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
    /// Where events go.
    journal: JournalWriter,
    /// The name of the current journal: the last event before its records.
    journal_start: Position,
    /// The current journal's file was deleted (it led nowhere): the next
    /// snapshot starts a new one even at the same point.
    journal_deleted: bool,
    /// Whether the directory entry of the current journal was synced.
    journal_entry_synced: bool,
    /// Whether events are written. See [`Saving::stop`].
    accepting: bool,
    /// Why saving stopped, if it did; logged once.
    stopped: Option<String>,
    /// The current journal was started after saving stopped, so it only
    /// leads anywhere once the snapshot it follows is committed.
    on_trial: bool,
    /// The last event a committed snapshot was taken after.
    committed: Option<Position>,
    /// Bytes of saved state besides the current journal, as last measured.
    other_bytes: Option<u64>,
    /// Room kept for the snapshot being written.
    reserved: u64,
    /// The largest snapshot taken yet, uncompressed. Twice that is kept
    /// free for the next one, so that a stopped journal never leaves too
    /// little room for the snapshot that starts saving again.
    largest_snapshot: u64,
    /// When the next snapshot is due, if the screen changed.
    snapshot_at: Option<Instant>,
    /// No snapshot before this, after one failed.
    not_before: Option<Instant>,
    /// The last snapshot failure logged.
    last_failure: Option<String>,
    /// When the journal must be synced, if a record was written.
    sync_at: Option<Instant>,
    /// The I/O running on a blocking thread.
    job: Option<Job>,
}

/// I/O running on a blocking thread.
enum Job {
    /// Syncing the journal. A snapshot due meanwhile starts at once and
    /// takes over the sync's handle: its I/O follows the sync.
    Sync(JoinHandle<JobDone>),
    /// Writing a snapshot (after a sync it took over, if any).
    Snapshot(JoinHandle<JobDone>),
}

impl Job {
    fn handle(&mut self) -> &mut JoinHandle<JobDone> {
        match self {
            Job::Sync(handle) | Job::Snapshot(handle) => handle,
        }
    }
}

/// Logs a journal sync that failed.
fn sync_failed(error: impl std::fmt::Display) {
    log(format_args!("cannot sync the journal: {error}"));
}

/// What a blocking job did.
pub(super) enum JobDone {
    /// The journal was synced.
    Synced(io::Result<()>),
    /// A snapshot was committed and what it covers retired; the bytes now
    /// saved besides the journal that follows it.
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
        let journal = new_journal(dir, session, start, size)?;
        Ok(Saving {
            dir: dir.to_owned(),
            session: session.clone(),
            options,
            journal,
            journal_start: start,
            journal_deleted: false,
            journal_entry_synced: false,
            accepting: true,
            stopped: None,
            on_trial: false,
            committed: None,
            other_bytes: None,
            reserved: 0,
            largest_snapshot: 0,
            snapshot_at: None,
            not_before: None,
            last_failure: None,
            sync_at: None,
            job: None,
        })
    }

    /// Starts a Recovered Session's new generation from `snapshot`, the
    /// terminal it starts with (the old screen and the banner): commits it
    /// as `snapshot.<generation>.0`, starts `journal.<generation>.0` after
    /// it, then deletes the older generations' files, which it replaces.
    /// Killed at any point, this leaves a readable chain: the old files, or
    /// the new snapshot. If the snapshot can't be saved (it doesn't fit in
    /// the quota, say), the old files stay until the first snapshot of the
    /// new generation is.
    pub(super) fn start_recovered(
        dir: &Path,
        session: &SessionId,
        options: SavingOptions,
        generation: u64,
        size: Size,
        snapshot: &[u8],
    ) -> io::Result<Saving> {
        let start = Position {
            generation,
            sequence: 0,
        };
        let committed = if snapshot.len() as u64 + JOURNAL_HEADER_ROOM > options.storage_quota {
            log(format_args!(
                "the Recovered screen ({} bytes) does not fit in the storage quota of {} bytes",
                snapshot.len(),
                options.storage_quota
            ));
            false
        } else {
            let header = SnapshotHeader {
                format: SNAPSHOT_FORMAT,
                session_id: session.as_str().to_owned(),
                release_id: ReleaseIdentity::current().release_id.to_owned(),
                snapshot_format: neno_vt::snapshot_format().to_owned(),
                generation,
                sequence: 0,
                cols: size.cols,
                rows: size.rows,
                compression: String::new(),
                len: 0,
                compressed_len: 0,
                crc32: 0,
                created_at: crate::record::now(),
            };
            let bytes = encode_snapshot_file(header, snapshot);
            match write_atomically(dir, &snapshot_name(generation, 0), &bytes) {
                Ok(()) => true,
                Err(error) => {
                    log(format_args!("cannot save the Recovered screen: {error}"));
                    false
                }
            }
        };
        let mut saving = Saving::start(dir, session, options, generation, size)?;
        if committed {
            retire(dir, start)?;
            saving.committed = Some(start);
            saving.largest_snapshot = snapshot.len() as u64;
        }
        Ok(saving)
    }

    /// Waits for the next thing to do: a finished job, or a snapshot or
    /// sync that is due. A sync waits while any job runs; a snapshot only
    /// while another snapshot is written, so that the journal it replaces
    /// stops growing as soon as it is due, however long the disk takes to
    /// sync (the journal could otherwise reach the quota before the first
    /// snapshot, and none would ever fit next to it).
    pub(super) async fn next(&mut self) -> Work {
        let (snapshot_at, sync_at) = match self.job {
            Some(Job::Sync(_)) => (self.snapshot_at, None),
            Some(Job::Snapshot(_)) => (None, None),
            None => (self.snapshot_at, self.sync_at),
        };
        let job = &mut self.job;
        tokio::select! {
            biased;
            done = async { job.as_mut().expect("a job").handle().await }, if job.is_some() => {
                *job = None;
                Work::Done(done.unwrap_or_else(|error| {
                    JobDone::Synced(Err(io::Error::other(error)))
                }))
            }
            () = sleep_until_or_never(snapshot_at) => Work::Snapshot,
            () = sleep_until_or_never(sync_at) => Work::Sync,
        }
    }

    /// Whether a snapshot is due now and may start: no other snapshot is
    /// being written.
    fn snapshot_due_now(&self) -> bool {
        self.snapshot_at.is_some_and(|at| at <= Instant::now())
            && !matches!(self.job, Some(Job::Snapshot(_)))
    }

    /// Waits for the running job, before the Session's directory goes.
    pub(super) async fn finish(&mut self) {
        if let Some(mut job) = self.job.take() {
            let _ = job.handle().await;
        }
    }

    /// Waits for the running job and syncs what the journal holds: the
    /// worker stops, and the Session stays Interrupted.
    pub(super) async fn flush(&mut self) {
        self.finish().await;
        if self.sync_at.is_some() {
            self.sync();
            self.finish().await;
        }
    }

    /// Arms a snapshot for `at`, or keeps an earlier one, but never before
    /// [`Saving::not_before`].
    fn arm_snapshot(&mut self, at: Instant) {
        let at = self.not_before.map_or(at, |not_before| at.max(not_before));
        self.snapshot_at = Some(self.snapshot_at.map_or(at, |armed| armed.min(at)));
    }

    /// Bytes of saved state besides the current journal, measured if they
    /// aren't known.
    fn other_bytes(&mut self) -> u64 {
        let journal = journal_name(self.journal_start.generation, self.journal_start.sequence);
        *self
            .other_bytes
            .get_or_insert_with(|| saved_bytes(&self.dir, Some(&journal)))
    }

    /// Files besides the journal changed (the shell's history, the
    /// Session's record): measure them again before the next record.
    pub(super) fn others_changed(&mut self) {
        self.other_bytes = None;
    }

    /// Stops writing events until a snapshot starts saving again, and tries
    /// one at once.
    fn stop(&mut self, reason: String) {
        self.accepting = false;
        if self.stopped.is_none() {
            log(format_args!(
                "saving the screen stopped: {reason}; it starts again with the next snapshot"
            ));
            self.stopped = Some(reason);
        }
        self.arm_snapshot(Instant::now());
    }

    /// Writes a record to the journal, and arms the sync and the snapshot.
    fn append(&mut self, record: &[u8]) {
        let now = Instant::now();
        // The screen changed.
        self.arm_snapshot(now + self.options.snapshot_interval);
        if !self.accepting {
            return;
        }
        let quota = self.options.storage_quota;
        let usage = self.other_bytes()
            + OTHERS_ROOM
            + self.reserved
            + 2 * self.largest_snapshot
            + self.journal.len()
            + record.len() as u64;
        if usage > quota {
            return self.stop(format!(
                "the Session's saved state reached its storage quota of {quota} bytes"
            ));
        }
        if usage > quota / 2 && self.reserved == 0 {
            // A snapshot replaces the journal.
            self.arm_snapshot(now);
        }
        if let Err(error) = self.journal.append(record) {
            return self.stop(format!("cannot write the journal: {error}"));
        }
        self.sync_at.get_or_insert(now + SYNC_DELAY);
    }

    /// Syncs the journal on a blocking thread.
    fn sync(&mut self) {
        self.sync_at = None;
        let file = match self.journal.file().try_clone() {
            Ok(file) => file,
            Err(error) => return sync_failed(error),
        };
        let entry = !self.journal_entry_synced;
        self.journal_entry_synced = true;
        let dir = self.dir.clone();
        let name = journal_name(self.journal_start.generation, self.journal_start.sequence);
        self.job = Some(Job::Sync(tokio::task::spawn_blocking(move || {
            JobDone::Synced(sync_journal(&file, &dir, &name, entry))
        })));
    }

    /// Writes the snapshot `data` of the terminal after event `position`,
    /// of `size`, on a blocking thread, after starting the journal for the
    /// events that follow (unless the current one starts there).
    fn save_snapshot(&mut self, position: Position, size: Size, data: Vec<u8>) {
        self.largest_snapshot = self.largest_snapshot.max(data.len() as u64);
        let rotate = self.journal_start != position || self.journal_deleted;
        // Measured afresh: other files (the record, history) change too.
        let journal = journal_name(self.journal_start.generation, self.journal_start.sequence);
        let other_bytes = saved_bytes(&self.dir, Some(&journal));
        self.other_bytes = Some(other_bytes);
        let needed = other_bytes
            + OTHERS_ROOM
            + self.journal.len()
            + data.len() as u64
            + if rotate { JOURNAL_HEADER_ROOM } else { 0 };
        let quota = self.options.storage_quota;
        if needed > quota {
            return self.failed(format!(
                "a snapshot of {} bytes does not fit in the storage quota of {quota} bytes \
                 next to the {} bytes saved",
                data.len(),
                other_bytes + self.journal.len()
            ));
        }
        let old_journal = if rotate {
            match new_journal(&self.dir, &self.session, position, size) {
                Ok(journal) => {
                    self.other_bytes = Some(other_bytes + self.journal.len());
                    self.journal_start = position;
                    self.journal_deleted = false;
                    self.journal_entry_synced = false;
                    Some(std::mem::replace(&mut self.journal, journal))
                }
                Err(error) => {
                    return self.failed(format!("cannot start a new journal: {error}"));
                }
            }
        } else {
            None
        };
        if !self.accepting {
            self.accepting = true;
            self.on_trial = true;
        }
        self.reserved = data.len() as u64;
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
            created_at: crate::record::now(),
        };
        let dir = self.dir.clone();
        // A sync still running goes first, one job at a time: this job
        // takes over its handle, and logs its failure.
        let sync = match self.job.take() {
            Some(Job::Sync(handle)) => Some(handle),
            Some(Job::Snapshot(_)) => unreachable!("a snapshot while another is written"),
            None => None,
        };
        self.job = Some(Job::Snapshot(tokio::spawn(async move {
            if let Some(sync) = sync {
                match sync.await {
                    Ok(JobDone::Synced(Err(error))) => sync_failed(error),
                    Err(error) => sync_failed(error),
                    Ok(_) => {}
                }
            }
            tokio::task::spawn_blocking(move || {
                let result = write_snapshot(&dir, header, &data, old_journal.as_ref());
                JobDone::Snapshot(position, result)
            })
            .await
            .unwrap_or_else(|error| JobDone::Snapshot(position, Err(io::Error::other(error))))
        })));
    }

    /// Takes in a finished job's result.
    fn done(&mut self, done: JobDone) {
        match done {
            JobDone::Synced(Ok(())) => {}
            JobDone::Synced(Err(error)) => sync_failed(error),
            JobDone::Snapshot(position, result) => {
                self.reserved = 0;
                match result {
                    Ok(other_bytes) => self.committed(position, other_bytes),
                    Err(error) => {
                        if self.on_trial {
                            // The journal after it leads nowhere.
                            self.on_trial = false;
                            self.accepting = false;
                            self.journal_deleted = true;
                            self.other_bytes = None;
                            remove(
                                &self
                                    .dir
                                    .join(journal_name(position.generation, position.sequence)),
                            );
                        }
                        self.failed(format!(
                            "cannot save a snapshot after event {}: {error}",
                            position.sequence
                        ));
                    }
                }
            }
        }
    }

    /// A snapshot was committed.
    fn committed(&mut self, position: Position, other_bytes: u64) {
        self.committed = Some(position);
        self.not_before = None;
        self.last_failure = None;
        self.on_trial = false;
        if self.journal_start == position {
            self.other_bytes = Some(other_bytes);
            self.journal_entry_synced = true;
        }
        if self.accepting && self.stopped.take().is_some() {
            log(format_args!("saving the screen started again"));
        }
    }

    /// A snapshot could not be saved: try again after an interval if the
    /// saved screen is behind.
    fn failed(&mut self, reason: String) {
        if self.last_failure.as_ref() != Some(&reason) {
            log(format_args!("{reason}"));
            self.last_failure = Some(reason);
        }
        let retry = Instant::now() + self.options.snapshot_interval;
        self.not_before = Some(retry);
        if !self.accepting {
            self.arm_snapshot(retry);
        }
    }
}

/// Starts the journal of the events after `start`, in `dir`.
fn new_journal(
    dir: &Path,
    session: &SessionId,
    start: Position,
    size: Size,
) -> io::Result<JournalWriter> {
    let header = JournalHeader {
        format: JOURNAL_FORMAT,
        session_id: session.as_str().to_owned(),
        release_id: ReleaseIdentity::current().release_id.to_owned(),
        generation: start.generation,
        sequence: start.sequence,
        cols: size.cols,
        rows: size.rows,
        created_at: crate::record::now(),
    };
    JournalWriter::create(
        dir,
        &journal_name(start.generation, start.sequence),
        &header,
    )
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
        // A snapshot due at once (past half of the quota, or saving
        // stopped) is taken here: through `Saving::next` it would wait for
        // a timer, which a flood of output can hold off for megabytes.
        if self.saving.snapshot_due_now() {
            self.take_snapshot();
        }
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
        if self.saving.committed == Some(position) {
            return;
        }
        match self.terminal.snapshot() {
            Ok(data) => self.saving.save_snapshot(position, self.size, data),
            Err(error) => log(format_args!("cannot take a snapshot: {error}")),
        }
    }
}

/// Syncs the data of the journal `name` in `dir`, and the directory entry
/// of a new one.
fn sync_journal(file: &File, dir: &Path, name: &str, entry: bool) -> io::Result<()> {
    file.sync_data()?;
    disk_trace::record(dir, || format!("sync {name}"));
    if entry {
        File::open(dir)?.sync_all()?;
        disk_trace::record(dir, || "sync dir".to_owned());
    }
    Ok(())
}

/// Commits a snapshot and retires what it covers. Returns the bytes saved
/// besides the journal after the snapshot.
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
        disk_trace::record(dir, || "sync the old journal".to_owned());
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
    Ok(saved_bytes(dir, Some(&journal)))
}

/// Bytes of the Session's saved state: the files in its directory and its
/// subdirectories but the worker's log and `except`.
fn saved_bytes(dir: &Path, except: Option<&str>) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            name != LOG_FILE && (except.is_none() || name.to_str() != except)
        })
        .map(|entry| match entry.metadata() {
            // The shell integration's files: the Session's history.
            Ok(meta) if meta.is_dir() => saved_bytes(&entry.path(), None),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

fn remove(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        log(format_args!("cannot delete {}: {error}", path.display()));
    }
    if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
        disk_trace::record(dir, || format!("delete {}", name.to_string_lossy()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(sequence: u64) -> Vec<u8> {
        encode_record(1, sequence, JournalEvent::Output(b"hello"))
    }

    fn start(name: &str) -> (PathBuf, Saving) {
        let dir = std::env::temp_dir().join(format!("neno-saving-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let session = SessionId::generate().unwrap();
        let size = Size { cols: 80, rows: 24 };
        let saving = Saving::start(&dir, &session, SavingOptions::default(), 1, size).unwrap();
        (dir, saving)
    }

    /// Runs the work [`Saving::next`] asks for, as the event loop does.
    async fn next(saving: &mut Saving) -> &'static str {
        match saving.next().await {
            Work::Sync => {
                saving.sync();
                "sync"
            }
            Work::Snapshot => "snapshot",
            Work::Done(done) => {
                let what = match &done {
                    JobDone::Synced(result) => {
                        result.as_ref().unwrap();
                        "synced"
                    }
                    JobDone::Snapshot(_, result) => {
                        result.as_ref().unwrap();
                        "committed"
                    }
                };
                saving.done(done);
                what
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_journal_is_synced_a_second_after_a_record_and_not_while_idle() {
        let (dir, mut saving) = start("sync");
        // Nothing written: nothing is ever due.
        let idle = tokio::time::timeout(Duration::from_secs(3600), saving.next()).await;
        assert!(idle.is_err(), "an idle journal is never synced");
        disk_trace::take(&dir);

        let written = Instant::now();
        saving.append(&record(1));
        tokio::time::advance(Duration::from_millis(400)).await;
        saving.append(&record(2));
        assert_eq!(next(&mut saving).await, "sync");
        assert_eq!(
            written.elapsed(),
            SYNC_DELAY,
            "synced a second after the first record, however many follow"
        );
        assert_eq!(next(&mut saving).await, "synced");
        assert_eq!(
            disk_trace::take(&dir),
            ["sync journal.1.0", "sync dir"],
            "the new journal's directory entry is synced with it"
        );

        let written = Instant::now();
        saving.append(&record(3));
        assert_eq!(next(&mut saving).await, "sync");
        assert_eq!(written.elapsed(), SYNC_DELAY);
        assert_eq!(next(&mut saving).await, "synced");
        assert_eq!(disk_trace::take(&dir), ["sync journal.1.0"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_the_shell_writes_never_push_the_saved_state_over_the_quota() {
        const QUOTA: u64 = 64 * 1024;
        let (dir, _) = start("others");
        let session = SessionId::generate().unwrap();
        let options = SavingOptions {
            storage_quota: QUOTA,
            ..SavingOptions::default()
        };
        let size = Size { cols: 80, rows: 24 };
        let mut saving = Saving::start(&dir, &session, options, 1, size).unwrap();
        fs::create_dir(dir.join("shell")).unwrap();
        let history = dir.join("shell/bash_history");
        // A command line in the history, as bash's `history -a` appends
        // it before it reports the prompt.
        let command = |bytes: usize| {
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&history)
                .unwrap();
            file.write_all(&vec![b'x'; bytes]).unwrap();
        };
        let output = vec![b'o'; 500];
        let mut sequence = 0;
        while saving.accepting {
            sequence += 1;
            saving.append(&encode_record(1, sequence, JournalEvent::Output(&output)));
            // The shell wrote to its history before the worker heard of it.
            command(200);
            saving.others_changed();
            let usage = saved_bytes(&dir, None);
            assert!(
                usage <= QUOTA,
                "{usage} bytes saved after record {sequence}"
            );
        }
        // Commands typed once saving stopped still go into the history.
        command(200);
        let usage = saved_bytes(&dir, None);
        assert!(usage <= QUOTA, "{usage} bytes saved after saving stopped");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A disk slow to sync doesn't hold back the snapshot due past half of
    /// the quota: the journal it replaces stops at once. Were it to keep
    /// growing until the sync ends, it could reach the quota before the
    /// first snapshot, which then never fits next to it (seen on CI).
    #[tokio::test]
    async fn a_snapshot_due_while_the_journal_is_synced_starts_at_once() {
        const QUOTA: u64 = 256 * 1024;
        let (dir, _) = start("slow-sync");
        let session = SessionId::generate().unwrap();
        let options = SavingOptions {
            storage_quota: QUOTA,
            snapshot_interval: Duration::from_secs(600),
        };
        let size = Size { cols: 80, rows: 24 };
        let mut saving = Saving::start(&dir, &session, options, 1, size).unwrap();
        // A sync that lasts until the test lets it end.
        let (synced, sync_ends) = tokio::sync::oneshot::channel::<()>();
        saving.job = Some(Job::Sync(tokio::spawn(async move {
            let _ = sync_ends.await;
            JobDone::Synced(Ok(()))
        })));

        let output = vec![b'o'; 1000];
        let mut sequence = 0;
        while saving.journal.len() <= QUOTA / 2 {
            sequence += 1;
            saving.append(&encode_record(1, sequence, JournalEvent::Output(&output)));
        }
        assert!(saving.snapshot_due_now(), "the snapshot waits for the sync");
        let due = tokio::time::timeout(Duration::from_secs(10), next(&mut saving)).await;
        assert_eq!(due, Ok("snapshot"), "the snapshot waits for the sync");
        let position = Position {
            generation: 1,
            sequence,
        };
        saving.save_snapshot(position, size, vec![0; 2000]);
        assert_eq!(
            saving.journal_start, position,
            "the journal goes on in a new file"
        );

        // The output goes on while the disk is slow: the old journal stays
        // as it is, and the new one has room.
        for _ in 0..50 {
            sequence += 1;
            saving.append(&encode_record(1, sequence, JournalEvent::Output(&output)));
        }
        assert!(saving.accepting, "saving stopped: {:?}", saving.stopped);
        synced.send(()).unwrap();
        assert_eq!(next(&mut saving).await, "committed");
        let mut names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                journal_name(1, position.sequence),
                snapshot_name(1, position.sequence)
            ]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_snapshot_is_synced_and_renamed_into_place_before_what_it_replaces_is_deleted() {
        let (dir, mut saving) = start("snapshot");
        saving.append(&record(1));
        disk_trace::take(&dir);
        let position = Position {
            generation: 1,
            sequence: 1,
        };
        saving.save_snapshot(position, Size { cols: 80, rows: 24 }, vec![0; 100]);
        assert_eq!(next(&mut saving).await, "committed");
        assert_eq!(
            disk_trace::take(&dir),
            [
                "sync the old journal",
                "write .snapshot.1.1.tmp",
                "sync .snapshot.1.1.tmp",
                "rename .snapshot.1.1.tmp snapshot.1.1",
                "sync dir",
                "delete journal.1.0",
            ]
        );
        let mut names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["journal.1.1", "snapshot.1.1"]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
