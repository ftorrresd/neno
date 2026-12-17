//! Sending a snapshot of a Session's screen.
//!
//! A snapshot (a libghostty-vt snapshot, or plain terminal output) can be
//! many megabytes, more than one frame holds. It travels as
//!
//! 1. [`SnapshotBegin`]: what it is, and its compressed and decompressed
//!    sizes;
//! 2. [`SnapshotChunk`]s of at most [`SNAPSHOT_CHUNK_LEN`] compressed bytes;
//! 3. [`SnapshotEnd`].
//!
//! [`encode_snapshot`] builds these messages. [`SnapshotReceiver`] puts them
//! back together within strict bounds: it refuses a snapshot whose declared
//! size exceeds the receiver's limit before reading any chunk, more chunk
//! data than declared, and data that decompresses to anything but exactly
//! the declared size (decompression stops at that size).

use std::fmt;

use crate::{Body, Compression, SnapshotBegin, SnapshotChunk, SnapshotEnd};

/// The most compressed bytes in one [`SnapshotChunk`], well inside a frame.
pub const SNAPSHOT_CHUNK_LEN: usize = 512 * 1024;

/// The largest decompressed snapshot a receiver should accept unless it has
/// a reason to choose another limit. A full 20,000-line scrollback at 400
/// columns is about 8 MiB as a libghostty-vt snapshot.
pub const MAX_SNAPSHOT_LEN: usize = 256 * 1024 * 1024;

/// zlib's fastest level: snapshots are taken on the worker's event loop.
const COMPRESSION_LEVEL: u8 = 1;

/// The messages that carry `data`: `begin`'s description of it (its
/// compression and sizes are filled in here), the chunks, and the end.
pub fn encode_snapshot(mut begin: SnapshotBegin, data: &[u8]) -> Vec<Body> {
    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(data, COMPRESSION_LEVEL);
    begin.compression = Compression::Zlib as i32;
    begin.compressed_len = compressed.len() as u64;
    begin.len = data.len() as u64;
    let mut bodies = Vec::with_capacity(compressed.len() / SNAPSHOT_CHUNK_LEN + 3);
    bodies.push(Body::SnapshotBegin(begin));
    bodies.extend(compressed.chunks(SNAPSHOT_CHUNK_LEN).map(|chunk| {
        Body::SnapshotChunk(SnapshotChunk {
            data: chunk.to_vec(),
        })
    }));
    bodies.push(Body::SnapshotEnd(SnapshotEnd {}));
    bodies
}

/// Why a snapshot was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotError {
    /// It declares more bytes than the receiver accepts.
    TooLarge {
        /// The declared size (compressed or not, whichever is over).
        len: u64,
        /// The receiver's limit.
        max: u64,
    },
    /// Its compression is one this Release doesn't know.
    UnknownCompression(i32),
    /// The chunks carry more data than the beginning declared.
    TooMuchData,
    /// It ended before all the declared data arrived.
    Truncated,
    /// The data doesn't decompress to exactly the declared size.
    Corrupt,
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SnapshotError::TooLarge { len, max } => {
                write!(
                    f,
                    "the snapshot is {len} bytes, more than the {max} accepted"
                )
            }
            SnapshotError::UnknownCompression(code) => {
                write!(f, "the snapshot uses unknown compression {code}")
            }
            SnapshotError::TooMuchData => f.write_str("the snapshot has more data than declared"),
            SnapshotError::Truncated => f.write_str("the snapshot ended early"),
            SnapshotError::Corrupt => f.write_str("the snapshot data is damaged"),
        }
    }
}

impl std::error::Error for SnapshotError {}

/// Puts a snapshot back together from its messages.
#[derive(Debug)]
pub struct SnapshotReceiver {
    begin: SnapshotBegin,
    compression: Compression,
    compressed: Vec<u8>,
}

impl SnapshotReceiver {
    /// Starts receiving the snapshot `begin` describes, refusing it if it
    /// would decompress to more than `max_len` bytes.
    pub fn new(begin: SnapshotBegin, max_len: usize) -> Result<SnapshotReceiver, SnapshotError> {
        let max = max_len as u64;
        let compression = Compression::try_from(begin.compression)
            .map_err(|_| SnapshotError::UnknownCompression(begin.compression))?;
        // zlib adds a few bytes to data it can't shrink; allow for that.
        let max_compressed = max + max / 64 + 1024;
        if begin.len > max {
            return Err(SnapshotError::TooLarge {
                len: begin.len,
                max,
            });
        }
        if begin.compressed_len > max_compressed {
            return Err(SnapshotError::TooLarge {
                len: begin.compressed_len,
                max: max_compressed,
            });
        }
        if compression == Compression::None && begin.compressed_len != begin.len {
            return Err(SnapshotError::Corrupt);
        }
        Ok(SnapshotReceiver {
            compressed: Vec::with_capacity(begin.compressed_len.min(64 << 20) as usize),
            compression,
            begin,
        })
    }

    /// What is being received.
    pub fn begin(&self) -> &SnapshotBegin {
        &self.begin
    }

    /// Adds the next chunk.
    pub fn chunk(&mut self, chunk: &SnapshotChunk) -> Result<(), SnapshotError> {
        let total = self.compressed.len() as u64 + chunk.data.len() as u64;
        if total > self.begin.compressed_len {
            return Err(SnapshotError::TooMuchData);
        }
        self.compressed.extend_from_slice(&chunk.data);
        Ok(())
    }

    /// At [`SnapshotEnd`]: the description and the decompressed bytes.
    pub fn finish(self) -> Result<(SnapshotBegin, Vec<u8>), SnapshotError> {
        if (self.compressed.len() as u64) < self.begin.compressed_len {
            return Err(SnapshotError::Truncated);
        }
        let data = match self.compression {
            Compression::None => self.compressed,
            Compression::Zlib => {
                // Decompression stops one byte past the declared size, so a
                // sender that understates it can't make us allocate more.
                let limit = (self.begin.len as usize).saturating_add(1);
                miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&self.compressed, limit)
                    .map_err(|_| SnapshotError::Corrupt)?
            }
        };
        if data.len() as u64 != self.begin.len {
            return Err(SnapshotError::Corrupt);
        }
        Ok((self.begin, data))
    }
}
