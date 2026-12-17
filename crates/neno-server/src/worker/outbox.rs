//! One connection's outgoing frames, shared by the event loop (which queues)
//! and the connection's writer task (which writes).
//!
//! Frames are written in the order they were queued. Each is one of:
//!
//! - an event ([`Kind::Event`]: output or a resize), or a reply
//!   ([`Kind::Reply`]). Both count towards the catch-up limit; queueing one
//!   past it fails, and the event loop then re-syncs or drops the attacher;
//! - part of a catch-up ([`Kind::Sync`]: the `Attached` reply and the
//!   replayed events or snapshot that follow it). Its size is already
//!   bounded, by the replay buffer or the snapshot, so it doesn't count.
//!
//! Nothing here ever waits for the peer: the event loop only queues.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::Notify;

/// An encoded frame, shared by every connection it goes to and the replay
/// buffer.
pub(super) type Frame = Arc<[u8]>;

/// What a queued frame is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// Output or a resize, in the Session's event order.
    Event,
    /// A reply to the connection's request.
    Reply,
    /// Part of a catch-up.
    Sync,
}

/// Queueing would take the connection past its catch-up limit.
#[derive(Debug)]
pub(super) struct Full;

#[derive(Default)]
struct State {
    frames: VecDeque<(Kind, Frame)>,
    /// Bytes of queued events and replies.
    counted: usize,
    /// Write what is queued, then close.
    closing: bool,
}

/// See the module docs.
#[derive(Default)]
pub(super) struct Outbox {
    state: Mutex<State>,
    ready: Notify,
}

impl Outbox {
    pub(super) fn new() -> Arc<Outbox> {
        Arc::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A panicking writer can't leave the queue half-changed: every
        // change is a single push or pop.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Queues an event or a reply, unless that would put more than `limit`
    /// counted bytes in the queue.
    pub(super) fn push(&self, kind: Kind, frame: Frame, limit: usize) -> Result<(), Full> {
        let mut state = self.state();
        if state.closing {
            return Ok(());
        }
        if state.counted + frame.len() > limit {
            return Err(Full);
        }
        state.counted += frame.len();
        state.frames.push_back((kind, frame));
        drop(state);
        self.ready.notify_one();
        Ok(())
    }

    /// Queues a catch-up.
    pub(super) fn push_sync(&self, frames: impl IntoIterator<Item = Frame>) {
        let mut state = self.state();
        if state.closing {
            return;
        }
        state
            .frames
            .extend(frames.into_iter().map(|frame| (Kind::Sync, frame)));
        drop(state);
        self.ready.notify_one();
    }

    /// Whether part of a catch-up is still waiting to be written.
    pub(super) fn has_pending_sync(&self) -> bool {
        self.state()
            .frames
            .iter()
            .any(|(kind, _)| *kind == Kind::Sync)
    }

    /// Replaces the queued events with a fresh catch-up. Queued replies
    /// stay, in order, ahead of it.
    pub(super) fn resync(&self, frames: impl IntoIterator<Item = Frame>) {
        let mut state = self.state();
        state.frames.retain(|(kind, _)| *kind != Kind::Event);
        state.counted = state.frames.iter().map(|(_, frame)| frame.len()).sum();
        drop(state);
        self.push_sync(frames);
    }

    /// Drops everything queued, queues `last`, and closes after writing it.
    pub(super) fn fail(&self, last: Frame) {
        let mut state = self.state();
        state.frames.clear();
        state.counted = last.len();
        state.frames.push_back((Kind::Reply, last));
        state.closing = true;
        drop(state);
        self.ready.notify_one();
    }

    /// Closes once everything queued is written.
    pub(super) fn close(&self) {
        self.state().closing = true;
        self.ready.notify_one();
    }

    /// The next frame to write, waiting for one; `None` once closed and
    /// empty.
    pub(super) async fn next(&self) -> Option<Frame> {
        loop {
            {
                let mut state = self.state();
                if let Some((kind, frame)) = state.frames.pop_front() {
                    if kind != Kind::Sync {
                        state.counted -= frame.len();
                    }
                    return Some(frame);
                }
                if state.closing {
                    return None;
                }
            }
            self.ready.notified().await;
        }
    }
}
