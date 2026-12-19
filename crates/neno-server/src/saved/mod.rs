//! A Session's saved screen: the snapshot and journal files in its state
//! directory, which let its screen and scrollback survive the worker dying
//! or the Host rebooting.
//!
//! Only the Session's worker writes them (see `worker::saving`); anyone may
//! read them with [`load`], which is what `neno-server session export` and
//! Recovery start from.
//!
//! # Files
//!
//! - `snapshot.<G>.<S>`: a libghostty-vt snapshot of the terminal after
//!   event `S` of generation `G` (see [`snapshot`]).
//! - `journal.<G>.<S>`: every event of generation `G` after event `S`, in
//!   order (see [`journal`]).
//!
//! `G` and `S` are decimal. Both kinds of file start with a [`FileHeader`].
//!
//! The saved screen is the newest snapshot that reads, followed by the
//! journal named after it, followed by the journal named after the last
//! event that one holds, and so on, each up to its last valid record. A
//! journal that starts the Session (`journal.<G>.0`) needs no snapshot: it
//! starts from an empty terminal of the size its header gives.
//!
//! # Versions
//!
//! Each file names its format: the magic, then `format` in its JSON header
//! ([`journal::JOURNAL_FORMAT`], [`snapshot::SNAPSHOT_FORMAT`]). Later
//! Releases add JSON fields (readers ignore fields they don't know) and
//! record kinds; anything an older reader would misread gets a new format
//! number. A snapshot's libghostty-vt bytes are only readable by a build
//! with the same `snapshot_format` ([`neno_vt::snapshot_format`]); other
//! Releases ask the writing Release's own binary to export the screen
//! ([`newest_writer`] names it). If that binary is gone, they read what they
//! can themselves: [`load`], then [`load_after_snapshot`].

pub mod journal;
pub mod snapshot;

use std::fs;
use std::io;
use std::path::Path;

use neno_vt::{Terminal, TerminalOptions};

use journal::{JournalEnd, JournalEvent, parse_journal};
use snapshot::decode_snapshot_file;

/// The longest JSON header a reader accepts.
const MAX_HEADER_LEN: usize = 64 * 1024;

/// The largest saved file a reader takes in. A journal never grows past
/// its Session's storage quota, which is at most this (the worker refuses
/// a larger one), and a snapshot file holds one compressed snapshot of at
/// most [`snapshot::MAX_SNAPSHOT_LEN`] bytes, well under it.
pub const MAX_FILE_LEN: u64 = 1 << 30;

/// Reads a whole file of at most `limit` bytes; a longer one is
/// [`io::ErrorKind::InvalidData`], refused unread if its size says so
/// (reading a gigabyte to find out takes seconds), and otherwise once
/// `limit` bytes of it are read.
pub fn read_capped(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let too_large = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} is larger than {limit} bytes, more than neno-server writes",
                path.display()
            ),
        )
    };
    let file = fs::File::open(path)?;
    if file.metadata()?.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    // It may grow while it is read.
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(bytes)
}

/// The start of every saved file:
///
/// ```text
/// [u8; 8]  magic        NENOJRNL or NENOSNAP
/// u32 BE   len          bytes of JSON, at most 64 KiB
/// [u8]     json         the header, UTF-8
/// u32 BE   crc          CRC-32 (IEEE) of everything before it
/// ```
pub struct FileHeader;

impl FileHeader {
    /// A header holding `json`.
    pub fn encode(magic: [u8; 8], json: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(16 + json.len());
        bytes.extend_from_slice(&magic);
        bytes.extend_from_slice(&(json.len() as u32).to_be_bytes());
        bytes.extend_from_slice(json);
        let crc = crc32fast::hash(&bytes);
        bytes.extend_from_slice(&crc.to_be_bytes());
        bytes
    }

    /// The JSON of a header at the start of `bytes`, and what follows it.
    pub fn decode(magic: [u8; 8], bytes: &[u8]) -> Result<(&[u8], &[u8]), HeaderError> {
        if bytes.len() < 12 {
            return Err(HeaderError::Truncated);
        }
        if bytes[..8] != magic {
            return Err(HeaderError::Invalid(
                "the file does not start with the right magic".into(),
            ));
        }
        let len = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
        if len > MAX_HEADER_LEN {
            return Err(HeaderError::Invalid(format!("a header of {len} bytes")));
        }
        let Some(crc) = bytes.get(12 + len..16 + len) else {
            return Err(HeaderError::Truncated);
        };
        if crc32fast::hash(&bytes[..12 + len]).to_be_bytes() != crc {
            return Err(HeaderError::Invalid("the header fails its checksum".into()));
        }
        Ok((&bytes[12..12 + len], &bytes[16 + len..]))
    }
}

/// Why a saved file's header can't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderError {
    /// The file ends before its header does.
    Truncated,
    /// The header is damaged or not a header.
    Invalid(String),
    /// A format this Release doesn't read.
    UnknownFormat(u32),
}

impl std::fmt::Display for HeaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HeaderError::Truncated => f.write_str("the file ends inside its header"),
            HeaderError::Invalid(reason) => f.write_str(reason),
            HeaderError::UnknownFormat(format) => write!(f, "unknown format {format}"),
        }
    }
}

impl std::error::Error for HeaderError {}

/// The name of the snapshot after event `sequence` of generation
/// `generation`.
pub fn snapshot_name(generation: u64, sequence: u64) -> String {
    format!("snapshot.{generation}.{sequence}")
}

/// The name of the journal of generation `generation` after event
/// `sequence`.
pub fn journal_name(generation: u64, sequence: u64) -> String {
    format!("journal.{generation}.{sequence}")
}

/// A point in a Session's events: after event `sequence` of generation
/// `generation`. Saved files are named after one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub generation: u64,
    pub sequence: u64,
}

/// Parses `<kind>.<generation>.<sequence>`.
fn parse_name(name: &str, kind: &str) -> Option<Position> {
    let rest = name.strip_prefix(kind)?.strip_prefix('.')?;
    let (generation, sequence) = rest.split_once('.')?;
    let number = |text: &str| {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse().ok())
            .flatten()
    };
    Some(Position {
        generation: number(generation)?,
        sequence: number(sequence)?,
    })
}

/// The saved files in a Session directory.
#[derive(Debug, Default)]
pub struct SavedFiles {
    /// Snapshots, oldest first.
    pub snapshots: Vec<Position>,
    /// Journals, oldest first.
    pub journals: Vec<Position>,
    /// Temporary files of snapshots that were never committed.
    pub leftovers: Vec<String>,
}

impl SavedFiles {
    pub fn list(dir: &Path) -> io::Result<SavedFiles> {
        let mut files = SavedFiles::default();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if let Some(position) = parse_name(&name, "snapshot") {
                files.snapshots.push(position);
            } else if let Some(position) = parse_name(&name, "journal") {
                files.journals.push(position);
            } else if name.starts_with(".snapshot.") {
                files.leftovers.push(name);
            }
        }
        files.snapshots.sort();
        files.journals.sort();
        Ok(files)
    }
}

/// A Session's screen as saved on disk.
pub struct SavedScreen {
    /// The terminal, with every saved event applied (side effects off).
    pub terminal: Terminal,
    /// The generation of the last event applied.
    pub generation: u64,
    /// The sequence number of the last event applied.
    pub sequence: u64,
    /// The Release that wrote the last file read.
    pub release_id: String,
    /// How the last journal read ended.
    pub journal_end: JournalEnd,
    /// Newer files that couldn't be read and were passed over, each with
    /// why: what they held is missing from the screen.
    pub passed_over: Vec<String>,
}

/// Why a saved screen can't be read.
#[derive(Debug)]
pub enum LoadError {
    /// Reading the directory or a file failed.
    Io(io::Error),
    /// Nothing usable is saved; the reasons, one per file tried.
    NothingSaved(Vec<String>),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Io(error) => write!(f, "{error}"),
            LoadError::NothingSaved(reasons) if reasons.is_empty() => {
                f.write_str("no saved screen")
            }
            LoadError::NothingSaved(reasons) => {
                write!(f, "no readable saved screen: {}", reasons.join("; "))
            }
        }
    }
}

impl std::error::Error for LoadError {}

impl From<io::Error> for LoadError {
    fn from(error: io::Error) -> LoadError {
        LoadError::Io(error)
    }
}

/// How many times [`load`] starts again because a file it listed was
/// deleted while it read: a running worker retires files as it saves.
const LOAD_ATTEMPTS: usize = 5;

/// Reads the saved screen in a Session directory: the newest snapshot that
/// reads, then the chain of journals after it. See the module docs.
pub fn load(dir: &Path, options: &TerminalOptions) -> Result<SavedScreen, LoadError> {
    retrying(|| load_once(dir, options, Start::Readable))
}

/// What the journals alone tell of the saved screen, for a Release that
/// can't read the newest snapshot and has nothing else to read it with
/// (another Release wrote it in a snapshot format this one doesn't know,
/// and that Release's binary is gone): the journal that follows that
/// snapshot, and the chain after it, applied to an empty terminal of the
/// size the journal starts at. Whatever the snapshot held is lost, so the
/// snapshot is listed in [`SavedScreen::passed_over`]. Fails if no journal
/// follows the newest snapshot.
pub fn load_after_snapshot(
    dir: &Path,
    options: &TerminalOptions,
) -> Result<SavedScreen, LoadError> {
    retrying(|| load_once(dir, options, Start::AfterNewestSnapshot))
}

/// The Release that wrote the newest saved file, as its header says: the
/// one whose own reader understands everything saved. `None` if there is
/// no saved file whose header reads. Headers in formats this Release
/// doesn't read still name their Release.
pub fn newest_writer(dir: &Path) -> io::Result<Option<String>> {
    /// The one field read from a header of any format.
    #[derive(serde::Deserialize)]
    struct Writer {
        release_id: String,
    }
    let files = SavedFiles::list(dir)?;
    let mut newest: Vec<(Position, bool)> = files
        .snapshots
        .iter()
        .map(|&position| (position, true))
        .chain(files.journals.iter().map(|&position| (position, false)))
        .collect();
    // Newest first; a snapshot before a journal at the same point.
    newest.sort_by(|a, b| b.cmp(a));
    for (position, is_snapshot) in newest {
        let (name, magic) = if is_snapshot {
            (
                snapshot_name(position.generation, position.sequence),
                snapshot::SNAPSHOT_MAGIC,
            )
        } else {
            (
                journal_name(position.generation, position.sequence),
                journal::JOURNAL_MAGIC,
            )
        };
        let head = match read_head(&dir.join(name)) {
            Ok(head) => head,
            // Retired meanwhile by a running worker.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let writer = FileHeader::decode(magic, &head)
            .ok()
            .and_then(|(json, _)| serde_json::from_slice::<Writer>(json).ok());
        if let Some(writer) = writer {
            return Ok(Some(writer.release_id));
        }
    }
    Ok(None)
}

/// The start of a file: as much as its header may take.
fn read_head(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut head = Vec::new();
    fs::File::open(path)?
        .take(16 + MAX_HEADER_LEN as u64)
        .read_to_end(&mut head)?;
    Ok(head)
}

/// Runs `load` again while a file it listed is deleted under it.
fn retrying(
    mut load: impl FnMut() -> Result<SavedScreen, LoadError>,
) -> Result<SavedScreen, LoadError> {
    let mut attempt = 1;
    loop {
        match load() {
            Err(LoadError::Io(error))
                if error.kind() == io::ErrorKind::NotFound && attempt < LOAD_ATTEMPTS =>
            {
                attempt += 1;
            }
            result => return result,
        }
    }
}

/// Where a saved screen starts: a terminal after event `position`.
struct Base {
    terminal: Terminal,
    position: Position,
    release_id: String,
}

/// Where [`load_once`] starts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    /// From the newest snapshot that reads, or journal that starts a
    /// generation.
    Readable,
    /// From an empty terminal, with the journal that follows the newest
    /// snapshot.
    AfterNewestSnapshot,
}

fn load_once(
    dir: &Path,
    options: &TerminalOptions,
    start: Start,
) -> Result<SavedScreen, LoadError> {
    let files = SavedFiles::list(dir)?;
    if start == Start::AfterNewestSnapshot {
        return load_after_newest_snapshot(dir, &files, options);
    }
    let mut reasons = Vec::new();
    let mut base = None;
    // Snapshots, and journals that start a generation, newest first; a
    // snapshot before a journal at the same point.
    let mut starts: Vec<(Position, bool)> = files
        .snapshots
        .iter()
        .map(|&position| (position, true))
        .chain(
            files
                .journals
                .iter()
                .filter(|position| position.sequence == 0)
                .map(|&position| (position, false)),
        )
        .collect();
    starts.sort_by(|a, b| b.cmp(a));
    for (position, is_snapshot) in starts {
        let (name, found) = if is_snapshot {
            let name = snapshot_name(position.generation, position.sequence);
            let found = read_snapshot(
                &read_capped(&dir.join(&name), MAX_FILE_LEN)?,
                position,
                options,
            );
            (name, found)
        } else {
            let name = journal_name(position.generation, position.sequence);
            let found = start_of_journal(&read_capped(&dir.join(&name), MAX_FILE_LEN)?, options);
            (name, found)
        };
        match found {
            Ok((terminal, release_id)) => {
                base = Some(Base {
                    terminal,
                    position,
                    release_id,
                });
                break;
            }
            Err(reason) => reasons.push(format!("{name}: {reason}")),
        }
    }
    let Some(base) = base else {
        return Err(LoadError::NothingSaved(reasons));
    };
    apply_journals(dir, &files, base, reasons)
}

/// [`Start::AfterNewestSnapshot`].
fn load_after_newest_snapshot(
    dir: &Path,
    files: &SavedFiles,
    options: &TerminalOptions,
) -> Result<SavedScreen, LoadError> {
    let nothing = |reason: &str| Err(LoadError::NothingSaved(vec![reason.to_owned()]));
    let Some(&position) = files.snapshots.last() else {
        return nothing("there is no snapshot");
    };
    if !files.journals.contains(&position) {
        return nothing("no journal follows the newest snapshot");
    }
    let name = journal_name(position.generation, position.sequence);
    let (terminal, release_id) =
        start_of_journal(&read_capped(&dir.join(&name), MAX_FILE_LEN)?, options)
            .map_err(|reason| LoadError::NothingSaved(vec![format!("{name}: {reason}")]))?;
    let snapshot = snapshot_name(position.generation, position.sequence);
    let base = Base {
        terminal,
        position,
        release_id,
    };
    apply_journals(
        dir,
        files,
        base,
        vec![format!(
            "{snapshot}: not read; only the journal after it is"
        )],
    )
}

/// Applies the chain of journals that starts at `base`'s position.
/// `passed_over` lists the newer files that weren't read.
fn apply_journals(
    dir: &Path,
    files: &SavedFiles,
    base: Base,
    passed_over: Vec<String>,
) -> Result<SavedScreen, LoadError> {
    let Base {
        mut terminal,
        position: mut at,
        mut release_id,
    } = base;
    let mut journal_end = JournalEnd::Complete;
    while files.journals.contains(&at) {
        let name = journal_name(at.generation, at.sequence);
        let bytes = read_capped(&dir.join(&name), MAX_FILE_LEN)?;
        let journal = match parse_journal(&bytes) {
            Ok(journal) => journal,
            Err(error) => {
                journal_end = JournalEnd::Damaged(format!("{name}: {error}"));
                break;
            }
        };
        if (journal.header.generation, journal.header.sequence) != (at.generation, at.sequence) {
            journal_end = JournalEnd::Damaged(format!("{name}: its header names another point"));
            break;
        }
        release_id = journal.header.release_id.clone();
        let start = at;
        journal_end = journal.end.clone();
        for record in &journal.records {
            if let Err(error) = apply(&mut terminal, record.event) {
                journal_end = JournalEnd::Damaged(format!("{name}: {error}"));
                break;
            }
            at.sequence = record.sequence;
        }
        // Only a journal that ends whole leads on to the next one.
        if journal_end != JournalEnd::Complete || at == start {
            break;
        }
    }
    Ok(SavedScreen {
        terminal,
        generation: at.generation,
        sequence: at.sequence,
        release_id,
        journal_end,
        passed_over,
    })
}

/// A terminal from a snapshot file named after `position`, and the
/// Release that wrote it.
fn read_snapshot(
    bytes: &[u8],
    position: Position,
    options: &TerminalOptions,
) -> Result<(Terminal, String), String> {
    let (header, data) = decode_snapshot_file(bytes).map_err(|error| error.to_string())?;
    if (header.generation, header.sequence) != (position.generation, position.sequence) {
        return Err("its header names another point".to_owned());
    }
    if header.snapshot_format != neno_vt::snapshot_format() {
        return Err(format!(
            "written by Release {} in snapshot format {}, which this Release can't read",
            header.release_id, header.snapshot_format
        ));
    }
    let terminal = Terminal::from_snapshot(&data, options).map_err(|error| error.to_string())?;
    Ok((terminal, header.release_id))
}

/// The empty terminal a journal that starts a generation applies to, and
/// the Release that wrote it.
fn start_of_journal(bytes: &[u8], options: &TerminalOptions) -> Result<(Terminal, String), String> {
    let journal = parse_journal(bytes).map_err(|error| error.to_string())?;
    let header = journal.header;
    let terminal = Terminal::with_options(header.cols.max(1), header.rows.max(1), options)
        .map_err(|error| error.to_string())?;
    Ok((terminal, header.release_id))
}

/// Applies a saved event to a terminal.
fn apply(terminal: &mut Terminal, event: JournalEvent<'_>) -> Result<(), neno_vt::Error> {
    match event {
        JournalEvent::Output(data) => terminal.write(data),
        JournalEvent::Resize { cols, rows } => terminal.resize(cols, rows)?,
    }
    Ok(())
}
