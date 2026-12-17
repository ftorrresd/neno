//! Snapshot files: `snapshot.<generation>.<sequence>`.
//!
//! A [`super::FileHeader`] (magic `NENOSNAP`) whose JSON is a
//! [`SnapshotHeader`], then `compressed_len` bytes: the libghostty-vt
//! snapshot of the terminal after the event the name gives, compressed with
//! zlib. The header's `crc32` covers those bytes; zlib's own checksum and
//! `len` cover the snapshot they decompress to.

use serde::{Deserialize, Serialize};

use super::{FileHeader, HeaderError};

/// The magic at the start of a snapshot file.
pub const SNAPSHOT_MAGIC: [u8; 8] = *b"NENOSNAP";

/// The snapshot file format this Release writes and reads.
pub const SNAPSHOT_FORMAT: u32 = 1;

/// The largest snapshot a reader decompresses. A full 20,000-line
/// scrollback at 400 columns is about 8 MiB.
pub const MAX_SNAPSHOT_LEN: u64 = neno_proto::MAX_SNAPSHOT_LEN as u64;

/// zlib's fastest level.
const COMPRESSION_LEVEL: u8 = 1;

/// What a snapshot's header says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotHeader {
    /// [`SNAPSHOT_FORMAT`].
    pub format: u32,
    /// The Session's ID.
    pub session_id: String,
    /// The Release whose worker wrote the snapshot.
    pub release_id: String,
    /// The libghostty-vt snapshot format ([`neno_vt::snapshot_format`]):
    /// only builds with the same one can read the snapshot.
    pub snapshot_format: String,
    /// The generation of the last event the snapshot includes.
    pub generation: u64,
    /// The sequence number of that event.
    pub sequence: u64,
    /// The terminal's width then.
    pub cols: u16,
    /// The terminal's height then.
    pub rows: u16,
    /// Always `zlib`.
    pub compression: String,
    /// Bytes of libghostty-vt snapshot.
    pub len: u64,
    /// Bytes after the header.
    pub compressed_len: u64,
    /// CRC-32 (IEEE) of the bytes after the header.
    pub crc32: u32,
    /// When it was written, in seconds since the Unix epoch.
    pub created_at: u64,
}

/// A snapshot file's bytes: `header` (its sizes and checksum filled in
/// here) and `data` compressed.
pub fn encode_snapshot_file(mut header: SnapshotHeader, data: &[u8]) -> Vec<u8> {
    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(data, COMPRESSION_LEVEL);
    header.compression = "zlib".to_owned();
    header.len = data.len() as u64;
    header.compressed_len = compressed.len() as u64;
    header.crc32 = crc32fast::hash(&compressed);
    let json = serde_json::to_vec(&header).expect("a snapshot header serialises");
    let mut bytes = FileHeader::encode(SNAPSHOT_MAGIC, &json);
    bytes.extend_from_slice(&compressed);
    bytes
}

/// Why a snapshot file can't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotFileError {
    /// Its header can't be read.
    Header(HeaderError),
    /// The data after the header is damaged or cut short.
    Damaged(String),
}

impl std::fmt::Display for SnapshotFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SnapshotFileError::Header(error) => write!(f, "{error}"),
            SnapshotFileError::Damaged(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for SnapshotFileError {}

/// Reads just a snapshot file's header.
pub fn read_snapshot_header(bytes: &[u8]) -> Result<(SnapshotHeader, &[u8]), SnapshotFileError> {
    let (json, rest) =
        FileHeader::decode(SNAPSHOT_MAGIC, bytes).map_err(SnapshotFileError::Header)?;
    let header: SnapshotHeader = serde_json::from_slice(json)
        .map_err(|error| SnapshotFileError::Header(HeaderError::Invalid(error.to_string())))?;
    if header.format != SNAPSHOT_FORMAT {
        return Err(SnapshotFileError::Header(HeaderError::UnknownFormat(
            header.format,
        )));
    }
    Ok((header, rest))
}

/// Reads a snapshot file: its header and the libghostty-vt snapshot,
/// checked against the header's sizes and checksums.
pub fn decode_snapshot_file(bytes: &[u8]) -> Result<(SnapshotHeader, Vec<u8>), SnapshotFileError> {
    let (header, compressed) = read_snapshot_header(bytes)?;
    let damaged = |reason: String| Err(SnapshotFileError::Damaged(reason));
    if header.compression != "zlib" {
        return damaged(format!("unknown compression {:?}", header.compression));
    }
    if compressed.len() as u64 != header.compressed_len {
        return damaged(format!(
            "{} bytes of data, not the {} its header gives",
            compressed.len(),
            header.compressed_len
        ));
    }
    if crc32fast::hash(compressed) != header.crc32 {
        return damaged("the data fails its checksum".to_owned());
    }
    if header.len > MAX_SNAPSHOT_LEN {
        return damaged(format!("a snapshot of {} bytes is too large", header.len));
    }
    let data =
        miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(compressed, header.len as usize)
            .map_err(|_| SnapshotFileError::Damaged("the data does not decompress".to_owned()))?;
    if data.len() as u64 != header.len {
        return damaged(format!(
            "the data decompresses to {} bytes, not {}",
            data.len(),
            header.len
        ));
    }
    Ok((header, data))
}
