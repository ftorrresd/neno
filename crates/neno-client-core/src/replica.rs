//! A Client's replica of an attached Session's terminal.
//!
//! The replica is a libghostty-vt terminal fed what the Session's worker
//! sends after an `Attach`: the `Attached` reply, then the catch-up it
//! announces (replayed events, or a snapshot in `SnapshotBegin`,
//! `SnapshotChunk`s and `SnapshotEnd`), then every `Output` and `Resized`
//! event in sequence. A snapshot can also arrive later, to re-sync a replica
//! that fell behind.
//!
//! It remembers the generation and sequence it has reached, so the next
//! attach ([`Replica::attach`]) can ask for only what it missed. It never
//! answers terminal queries; the worker does (ADR 0006).

use std::fmt;

use neno_proto::{
    Attach, Attached, Body, Digest, MAX_SNAPSHOT_LEN, SnapshotBegin, SnapshotError,
    SnapshotReceiver, SyncMethod,
};
use neno_vt::{SemanticDigest, Terminal, TerminalOptions};

/// Why the replica can't follow the Session any more. Attaching again (with
/// [`Replica::attach`]) catches it up.
#[derive(Debug)]
pub enum ReplicaError {
    /// An event arrived out of order.
    OutOfOrder {
        /// The generation and sequence the replica expected next.
        expected: (u64, u64),
        /// What arrived.
        got: (u64, u64),
    },
    /// An event arrived before the replica had caught up.
    NotCaughtUp,
    /// The worker offered to replay events from a position the replica isn't
    /// at.
    CannotReplay,
    /// A snapshot was refused.
    Snapshot(SnapshotError),
    /// A snapshot in another format arrived.
    SnapshotFormat(String),
    /// libghostty-vt couldn't load the snapshot.
    Terminal(neno_vt::Error),
}

impl fmt::Display for ReplicaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReplicaError::OutOfOrder { expected, got } => write!(
                f,
                "expected event {}:{} but got {}:{}",
                expected.0, expected.1, got.0, got.1
            ),
            ReplicaError::NotCaughtUp => f.write_str("an event arrived before the catch-up"),
            ReplicaError::CannotReplay => {
                f.write_str("the worker offered a replay from another position")
            }
            ReplicaError::Snapshot(error) => write!(f, "{error}"),
            ReplicaError::SnapshotFormat(format) => {
                write!(f, "a snapshot in format {format:?} can't be read")
            }
            ReplicaError::Terminal(error) => write!(f, "cannot load the snapshot: {error}"),
        }
    }
}

impl std::error::Error for ReplicaError {}

impl From<SnapshotError> for ReplicaError {
    fn from(error: SnapshotError) -> ReplicaError {
        ReplicaError::Snapshot(error)
    }
}

impl From<neno_vt::Error> for ReplicaError {
    fn from(error: neno_vt::Error) -> ReplicaError {
        ReplicaError::Terminal(error)
    }
}

/// See the module docs.
pub struct Replica {
    terminal: Option<Terminal>,
    generation: u64,
    sequence: u64,
    /// A snapshot being received.
    receiving: Option<SnapshotReceiver>,
    /// `Attached` announced a snapshot that hasn't arrived yet.
    awaiting_snapshot: bool,
    max_snapshot_len: usize,
}

impl Default for Replica {
    fn default() -> Replica {
        Replica::new()
    }
}

impl Replica {
    /// A replica with nothing in it yet, accepting snapshots up to
    /// [`MAX_SNAPSHOT_LEN`].
    pub fn new() -> Replica {
        Replica::with_max_snapshot_len(MAX_SNAPSHOT_LEN)
    }

    /// A replica that refuses snapshots larger than `max_snapshot_len`
    /// bytes, decompressed.
    pub fn with_max_snapshot_len(max_snapshot_len: usize) -> Replica {
        Replica {
            terminal: None,
            generation: 0,
            sequence: 0,
            receiving: None,
            awaiting_snapshot: false,
            max_snapshot_len,
        }
    }

    /// The `Attach` request for Session `session_id` at `cols` × `rows`
    /// (0 × 0 keeps the Session's size). It presents what the replica has,
    /// so the worker can send only what it missed.
    pub fn attach(&self, session_id: &str, cols: u32, rows: u32) -> Attach {
        let (generation, sequence) = self.position().unwrap_or((0, 0));
        Attach {
            session_id: session_id.to_owned(),
            cols,
            rows,
            generation,
            sequence,
            ..Attach::default()
        }
    }

    /// The generation and sequence of the last event applied, once the
    /// replica has caught up.
    pub fn position(&self) -> Option<(u64, u64)> {
        self.is_caught_up()
            .then_some((self.generation, self.sequence))
    }

    /// Whether the replica shows the Session as of [`Replica::position`].
    pub fn is_caught_up(&self) -> bool {
        self.terminal.is_some() && self.receiving.is_none() && !self.awaiting_snapshot
    }

    /// The replica's terminal, once it has one.
    pub fn terminal(&self) -> Option<&Terminal> {
        self.terminal.as_ref()
    }

    /// The replica's terminal, for rendering: a render state's update takes
    /// it mutably. Writing to it makes it disagree with the Session.
    pub fn terminal_mut(&mut self) -> Option<&mut Terminal> {
        self.terminal.as_mut()
    }

    /// The semantic digest of the replica's terminal.
    pub fn digest(&self) -> Option<SemanticDigest> {
        self.terminal.as_ref()?.semantic_digest().ok()
    }

    /// Whether the replica agrees with the worker's [`Digest`], or `None` if
    /// they describe different points in the Session.
    pub fn agrees_with(&self, digest: &Digest) -> Option<bool> {
        if self.position()? != (digest.generation, digest.sequence) {
            return None;
        }
        let theirs = SemanticDigest::from_bytes(&digest.digest)?;
        Some(self.digest()? == theirs)
    }

    /// Applies a message from the worker. Messages that don't concern the
    /// screen are ignored.
    pub fn apply(&mut self, body: &Body) -> Result<(), ReplicaError> {
        match body {
            Body::Attached(attached) => self.attached(attached),
            Body::SnapshotBegin(begin) => {
                self.receiving = Some(SnapshotReceiver::new(begin.clone(), self.max_snapshot_len)?);
                Ok(())
            }
            Body::SnapshotChunk(chunk) => match self.receiving.as_mut() {
                Some(receiving) => Ok(receiving.chunk(chunk)?),
                None => Err(ReplicaError::NotCaughtUp),
            },
            Body::SnapshotEnd(_) => {
                let receiving = self.receiving.take().ok_or(ReplicaError::NotCaughtUp)?;
                let (begin, data) = receiving.finish()?;
                self.load(&begin, &data)
            }
            Body::Output(output) => {
                self.next_event(output.generation, output.sequence)?
                    .write(&output.data);
                Ok(())
            }
            Body::Resized(resized) => {
                let cols = u16::try_from(resized.cols).unwrap_or(u16::MAX);
                let rows = u16::try_from(resized.rows).unwrap_or(u16::MAX);
                self.next_event(resized.generation, resized.sequence)?
                    .resize(cols, rows)?;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn attached(&mut self, attached: &Attached) -> Result<(), ReplicaError> {
        match attached.sync() {
            SyncMethod::Replay => {
                if self.position() != Some((attached.generation, attached.sequence)) {
                    return Err(ReplicaError::CannotReplay);
                }
            }
            _ => self.awaiting_snapshot = true,
        }
        Ok(())
    }

    /// Replaces the terminal with a snapshot's.
    fn load(&mut self, begin: &SnapshotBegin, data: &[u8]) -> Result<(), ReplicaError> {
        let terminal = match begin.method() {
            SyncMethod::Snapshot => {
                if begin.format != neno_vt::snapshot_format() {
                    return Err(ReplicaError::SnapshotFormat(begin.format.clone()));
                }
                Terminal::from_snapshot(data, &TerminalOptions::default())?
            }
            _ => {
                let cols = u16::try_from(begin.cols).unwrap_or(u16::MAX).max(1);
                let rows = u16::try_from(begin.rows).unwrap_or(u16::MAX).max(1);
                let mut terminal = Terminal::new(cols, rows)?;
                terminal.write(data);
                terminal
            }
        };
        self.terminal = Some(terminal);
        self.generation = begin.generation;
        self.sequence = begin.sequence;
        self.awaiting_snapshot = false;
        Ok(())
    }

    /// Checks that an event comes next, and returns the terminal to apply it
    /// to.
    fn next_event(
        &mut self,
        generation: u64,
        sequence: u64,
    ) -> Result<&mut Terminal, ReplicaError> {
        if !self.is_caught_up() {
            return Err(ReplicaError::NotCaughtUp);
        }
        let expected = (self.generation, self.sequence + 1);
        if (generation, sequence) != expected {
            return Err(ReplicaError::OutOfOrder {
                expected,
                got: (generation, sequence),
            });
        }
        self.sequence = sequence;
        self.terminal.as_mut().ok_or(ReplicaError::NotCaughtUp)
    }
}
