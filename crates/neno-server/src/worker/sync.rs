//! Events and catching up.
//!
//! Every change attachers must see in order (PTY output, a new size) is an
//! event with the Session's generation and the next sequence number. The
//! worker applies it to its terminal, keeps its frame in the replay buffer
//! and queues it for every attached connection.
//!
//! An attach presents the generation and last sequence the attacher has.
//! It catches up by, in order of preference:
//!
//! 1. replay, if the generation matches and the replay buffer still holds
//!    every event it missed;
//! 2. a libghostty-vt snapshot, if it named the same snapshot format as the
//!    worker in its `Hello` and didn't ask for plain terminal output;
//! 3. plain terminal output from the formatter.
//!
//! The catch-up is taken and queued in one step of the event loop, which is
//! also where events are queued, so it covers exactly the events up to the
//! sequence it names and the attacher gets every later one: snapshot and
//! subscription share one ordering boundary.
//!
//! An attacher whose queue goes past the catch-up limit is re-synced: its
//! queued events are replaced by a fresh snapshot. If it falls behind again
//! before that snapshot is written, it is dropped with `FellBehind`.

use std::io;

use neno_proto::{Body, Envelope, MAX_SNAPSHOT_LEN, SnapshotBegin, SyncMethod, encode_snapshot};

use super::clients::{ClientId, encode};
use super::outbox::Frame;
use super::{SessionState, log};

/// The first generation of a Session. Recovery starts the next one.
pub(super) const FIRST_GENERATION: u64 = 1;

/// How an attacher catches up.
pub(super) struct CatchUp {
    pub(super) method: SyncMethod,
    /// The catch-up covers the events up to this one.
    pub(super) sequence: u64,
    pub(super) frames: Vec<Frame>,
}

impl SessionState {
    /// Records an event built by `event` from the generation and its new
    /// sequence number, and queues it for every attacher.
    pub(super) fn publish(&mut self, event: impl FnOnce(u64, u64) -> Body) {
        self.sequence += 1;
        let body = event(self.generation, self.sequence);
        self.save_event(&body);
        let Some(frame) = encode(&Envelope::event(body)) else {
            return;
        };
        self.replay.push(self.sequence, frame.clone());
        for id in self.clients.broadcast(&frame) {
            self.resync(id);
        }
    }

    /// Catches a connection up after it fell behind, or drops it if it is
    /// still behind on its last catch-up.
    fn resync(&mut self, id: ClientId) {
        if self.clients.has_pending_sync(id) {
            return self.clients.fell_behind(id);
        }
        match self.catch_up(id, None) {
            Ok(catch_up) => {
                log(format_args!(
                    "re-synced a connection that fell behind, by {:?}",
                    catch_up.method
                ));
                self.clients.resync(id, catch_up.frames);
            }
            Err(error) => {
                log(format_args!("cannot re-sync a connection: {error}"));
                self.clients.fell_behind(id);
            }
        }
    }

    /// How connection `id` catches up from `presented`, the generation and
    /// sequence it has, if any.
    pub(super) fn catch_up(
        &self,
        id: ClientId,
        presented: Option<(u64, u64)>,
    ) -> io::Result<CatchUp> {
        let (plain_output, format) = self.clients.sync_preference(id).unwrap_or((true, ""));
        if !plain_output
            && let Some((generation, sequence)) = presented
            && generation == self.generation
            && let Some(frames) = self.replay.since(sequence, self.sequence)
        {
            return Ok(CatchUp {
                method: SyncMethod::Replay,
                sequence,
                frames,
            });
        }
        let snapshot = !plain_output && format == neno_vt::snapshot_format();
        self.snapshot(snapshot)
    }

    /// A snapshot of the terminal now: libghostty-vt's if `snapshot` (and it
    /// works and isn't too big), else plain terminal output.
    fn snapshot(&self, snapshot: bool) -> io::Result<CatchUp> {
        let snapshot = snapshot
            .then(|| self.terminal.snapshot().ok())
            .flatten()
            .filter(|data| data.len() <= MAX_SNAPSHOT_LEN);
        let (method, data) = match snapshot {
            Some(data) => (SyncMethod::Snapshot, data),
            None => (
                SyncMethod::PlainOutput,
                self.terminal
                    .plain_terminal_output()
                    .map_err(io::Error::other)?,
            ),
        };
        let begin = SnapshotBegin {
            generation: self.generation,
            sequence: self.sequence,
            method: method as i32,
            format: match method {
                SyncMethod::Snapshot => neno_vt::snapshot_format().to_owned(),
                _ => String::new(),
            },
            cols: self.size.cols.into(),
            rows: self.size.rows.into(),
            ..SnapshotBegin::default()
        };
        let frames = encode_snapshot(begin, &data)
            .into_iter()
            .map(|body| encode(&Envelope::event(body)))
            .collect::<Option<Vec<Frame>>>()
            .ok_or_else(|| io::Error::other("cannot encode the snapshot"))?;
        Ok(CatchUp {
            method,
            sequence: self.sequence,
            frames,
        })
    }
}
