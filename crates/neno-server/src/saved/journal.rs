//! Journal files: `journal.<generation>.<sequence>`.
//!
//! A journal holds the Session's events after the point its name gives, in
//! order. It starts with a [`super::FileHeader`] (magic `NENOJRNL`) whose
//! JSON is a [`JournalHeader`], then records, each
//!
//! ```text
//! u32 BE  len      bytes in `body`, 17..=MAX_RECORD_LEN
//! u32 BE  crc      CRC-32 (IEEE) of the 4 `len` bytes followed by `body`
//! body:   u8      kind     1 = output, 2 = resize
//!         u64 BE  generation
//!         u64 BE  sequence
//!         ...     payload  output: the bytes the shell wrote, as read from
//!                          the PTY; resize: u16 BE cols, u16 BE rows
//! ```
//!
//! The first record has the header's sequence + 1, and each later one the
//! next sequence; all have the header's generation. A reader stops at the
//! first record that is cut short, fails its CRC, breaks that order or has a
//! kind it doesn't know: everything before it is valid.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{FileHeader, HeaderError};

/// The magic at the start of a journal file.
pub const JOURNAL_MAGIC: [u8; 8] = *b"NENOJRNL";

/// The journal format this Release writes and reads.
pub const JOURNAL_FORMAT: u32 = 1;

/// The largest record body a reader accepts. The worker writes at most one
/// PTY read (64 KiB) per record.
pub const MAX_RECORD_LEN: usize = 1024 * 1024;

/// Bytes in a record's body before its payload: kind, generation, sequence.
const BODY_PREFIX_LEN: usize = 1 + 8 + 8;

const KIND_OUTPUT: u8 = 1;
const KIND_RESIZE: u8 = 2;

/// What a journal's header says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalHeader {
    /// [`JOURNAL_FORMAT`].
    pub format: u32,
    /// The Session's ID.
    pub session_id: String,
    /// The Release whose worker wrote the journal.
    pub release_id: String,
    /// The generation of every record.
    pub generation: u64,
    /// The last event before the journal's first record.
    pub sequence: u64,
    /// The Session's size at that point, so a journal that starts with the
    /// Session (sequence 0) can be replayed without a snapshot.
    pub cols: u16,
    /// See `cols`.
    pub rows: u16,
    /// When the journal was started, in seconds since the Unix epoch.
    pub created_at: u64,
}

/// A journal being written.
pub struct JournalWriter {
    file: File,
    /// Bytes written so far, header included.
    len: u64,
}

impl JournalWriter {
    /// Starts the journal `name` in `dir` (mode 0600; an old file of that
    /// name is replaced) and writes its header. The file is not synced.
    pub fn create(dir: &Path, name: &str, header: &JournalHeader) -> io::Result<JournalWriter> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(dir.join(name))?;
        let json = serde_json::to_vec(header).map_err(io::Error::other)?;
        let bytes = FileHeader::encode(JOURNAL_MAGIC, &json);
        file.write_all(&bytes)?;
        Ok(JournalWriter {
            file,
            len: bytes.len() as u64,
        })
    }

    /// Appends one record, in one write.
    pub fn append(&mut self, record: &[u8]) -> io::Result<()> {
        self.file.write_all(record)?;
        self.len += record.len() as u64;
        Ok(())
    }

    /// Bytes in the file. Never zero: the header comes first.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.len
    }

    /// The open file, to sync it.
    pub fn file(&self) -> &File {
        &self.file
    }
}

/// A record's bytes for `event`.
pub fn encode_record(generation: u64, sequence: u64, event: JournalEvent<'_>) -> Vec<u8> {
    let resize;
    let (kind, payload): (u8, &[u8]) = match event {
        JournalEvent::Output(data) => (KIND_OUTPUT, data),
        JournalEvent::Resize { cols, rows } => {
            resize = [cols.to_be_bytes(), rows.to_be_bytes()].concat();
            (KIND_RESIZE, &resize)
        }
    };
    let len = (BODY_PREFIX_LEN + payload.len()) as u32;
    let mut record = Vec::with_capacity(8 + len as usize);
    record.extend_from_slice(&len.to_be_bytes());
    record.extend_from_slice(&[0; 4]);
    record.push(kind);
    record.extend_from_slice(&generation.to_be_bytes());
    record.extend_from_slice(&sequence.to_be_bytes());
    record.extend_from_slice(payload);
    let mut crc = crc32fast::Hasher::new();
    crc.update(&record[..4]);
    crc.update(&record[8..]);
    record[4..8].copy_from_slice(&crc.finalize().to_be_bytes());
    record
}

/// How the valid part of a journal ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JournalEnd {
    /// After its last record.
    Complete,
    /// With a record cut short: a write that was interrupted, or is still
    /// going on.
    Incomplete,
    /// At a record that is damaged or out of order; the reason.
    Damaged(String),
}

/// One valid record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record<'a> {
    /// Its event's sequence number.
    pub sequence: u64,
    /// The event.
    pub event: JournalEvent<'a>,
}

/// An event as a journal records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalEvent<'a> {
    /// Bytes the shell wrote.
    Output(&'a [u8]),
    /// A new size.
    Resize {
        /// Width in cells.
        cols: u16,
        /// Height in cells.
        rows: u16,
    },
}

/// A journal read from its bytes: the header and every valid record.
#[derive(Debug)]
pub struct ParsedJournal<'a> {
    pub header: JournalHeader,
    pub records: Vec<Record<'a>>,
    pub end: JournalEnd,
}

/// Reads a journal: its header must be whole and valid; its records are
/// read up to the first one that isn't (see the module docs).
pub fn parse_journal(bytes: &[u8]) -> Result<ParsedJournal<'_>, HeaderError> {
    let (json, mut rest) = FileHeader::decode(JOURNAL_MAGIC, bytes)?;
    let header: JournalHeader =
        serde_json::from_slice(json).map_err(|error| HeaderError::Invalid(error.to_string()))?;
    if header.format != JOURNAL_FORMAT {
        return Err(HeaderError::UnknownFormat(header.format));
    }
    let mut records = Vec::new();
    let mut next = header.sequence + 1;
    let end = loop {
        if rest.is_empty() {
            break JournalEnd::Complete;
        }
        if rest.len() < 8 {
            break JournalEnd::Incomplete;
        }
        let len = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        let crc = u32::from_be_bytes(rest[4..8].try_into().unwrap());
        if !(BODY_PREFIX_LEN..=MAX_RECORD_LEN).contains(&len) {
            break JournalEnd::Damaged(format!("a record claims to be {len} bytes long"));
        }
        let Some(body) = rest.get(8..8 + len) else {
            break JournalEnd::Incomplete;
        };
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(&rest[..4]);
        hasher.update(body);
        if hasher.finalize() != crc {
            break JournalEnd::Damaged(format!("record {next} fails its checksum"));
        }
        let kind = body[0];
        let generation = u64::from_be_bytes(body[1..9].try_into().unwrap());
        let sequence = u64::from_be_bytes(body[9..17].try_into().unwrap());
        let payload = &body[BODY_PREFIX_LEN..];
        if generation != header.generation || sequence != next {
            break JournalEnd::Damaged(format!(
                "record {generation}.{sequence} found where {}.{next} belongs",
                header.generation
            ));
        }
        let event = match (kind, payload) {
            (KIND_OUTPUT, data) => JournalEvent::Output(data),
            (KIND_RESIZE, &[c0, c1, r0, r1]) => JournalEvent::Resize {
                cols: u16::from_be_bytes([c0, c1]),
                rows: u16::from_be_bytes([r0, r1]),
            },
            _ => break JournalEnd::Damaged(format!("record {next} has unknown kind {kind}")),
        };
        records.push(Record { sequence, event });
        next += 1;
        rest = &rest[8 + len..];
    };
    Ok(ParsedJournal {
        header,
        records,
        end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(generation: u64, sequence: u64) -> JournalHeader {
        JournalHeader {
            format: JOURNAL_FORMAT,
            session_id: "0123456789abcdef".to_owned(),
            release_id: "test".to_owned(),
            generation,
            sequence,
            cols: 80,
            rows: 24,
            created_at: 0,
        }
    }

    /// A journal of generation 3 after event 10, with these events.
    fn journal(events: &[JournalEvent<'_>]) -> (Vec<u8>, Vec<usize>) {
        let json = serde_json::to_vec(&header(3, 10)).unwrap();
        let mut bytes = FileHeader::encode(JOURNAL_MAGIC, &json);
        let mut ends = vec![bytes.len()];
        for (n, event) in events.iter().enumerate() {
            bytes.extend(encode_record(3, 11 + n as u64, *event));
            ends.push(bytes.len());
        }
        (bytes, ends)
    }

    const EVENTS: [JournalEvent<'static>; 4] = [
        JournalEvent::Output(b"$ echo hi\r\n"),
        JournalEvent::Resize {
            cols: 100,
            rows: 30,
        },
        JournalEvent::Output(b"hi\r\n\x1b[1m$ "),
        JournalEvent::Output(b""),
    ];

    #[test]
    fn every_record_reads_back_in_order() {
        let (bytes, _) = journal(&EVENTS);

        let parsed = parse_journal(&bytes).unwrap();

        assert_eq!(parsed.header, header(3, 10));
        assert_eq!(parsed.end, JournalEnd::Complete);
        let read: Vec<_> = parsed
            .records
            .iter()
            .map(|r| (r.sequence, r.event))
            .collect();
        assert_eq!(
            read,
            [
                (11, EVENTS[0]),
                (12, EVENTS[1]),
                (13, EVENTS[2]),
                (14, EVENTS[3])
            ]
        );
    }

    #[test]
    fn a_journal_cut_anywhere_reads_up_to_its_last_whole_record() {
        let (bytes, ends) = journal(&EVENTS);
        for cut in ends[0]..=bytes.len() {
            let parsed = parse_journal(&bytes[..cut]).unwrap();

            let whole = ends.iter().filter(|&&end| end <= cut).count() - 1;
            assert_eq!(parsed.records.len(), whole, "cut at {cut}");
            let expected = if ends.contains(&cut) {
                JournalEnd::Complete
            } else {
                JournalEnd::Incomplete
            };
            assert_eq!(parsed.end, expected, "cut at {cut}");
        }
    }

    #[test]
    fn a_journal_cut_inside_its_header_is_refused() {
        let (bytes, ends) = journal(&EVENTS);
        for cut in 0..ends[0] {
            assert_eq!(
                parse_journal(&bytes[..cut]).unwrap_err(),
                HeaderError::Truncated,
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn a_damaged_byte_ends_the_journal_before_its_record() {
        let (bytes, ends) = journal(&EVENTS);
        for at in ends[0]..bytes.len() {
            let mut damaged = bytes.clone();
            damaged[at] ^= 0x20;

            let parsed = parse_journal(&damaged).unwrap();

            let record = ends.iter().filter(|&&end| end <= at).count() - 1;
            assert_eq!(parsed.records.len(), record, "damage at {at}");
            assert!(
                matches!(parsed.end, JournalEnd::Damaged(_) | JournalEnd::Incomplete),
                "damage at {at}: {:?}",
                parsed.end
            );
        }
    }

    #[test]
    fn a_damaged_header_is_refused() {
        let (bytes, ends) = journal(&EVENTS);
        for at in 0..ends[0] {
            let mut damaged = bytes.clone();
            damaged[at] ^= 0x01;
            assert!(parse_journal(&damaged).is_err(), "damage at {at}");
        }
    }

    #[test]
    fn records_out_of_order_end_the_journal() {
        let (mut bytes, _) = journal(&EVENTS[..1]);
        // Event 13 where 12 belongs, then one from another generation.
        bytes.extend(encode_record(3, 13, EVENTS[2]));
        let parsed = parse_journal(&bytes).unwrap();
        assert_eq!(parsed.records.len(), 1);
        assert!(
            matches!(parsed.end, JournalEnd::Damaged(_)),
            "{:?}",
            parsed.end
        );

        let (mut bytes, _) = journal(&EVENTS[..1]);
        bytes.extend(encode_record(4, 12, EVENTS[2]));
        let parsed = parse_journal(&bytes).unwrap();
        assert_eq!(parsed.records.len(), 1);
        assert!(
            matches!(parsed.end, JournalEnd::Damaged(_)),
            "{:?}",
            parsed.end
        );
    }
}
