//! The replay buffer: the Session's most recent events, as encoded frames,
//! so an attacher that missed only a little catches up by replay instead of
//! a snapshot.

use std::collections::VecDeque;

use super::outbox::Frame;

/// The default size of the replay buffer, and of each attacher's catch-up
/// queue: 4 MiB.
pub(crate) const DEFAULT_REPLAY_BUFFER: usize = 4 * 1024 * 1024;

/// The last events, oldest first, holding at most `max_bytes` of frames.
pub(super) struct ReplayBuffer {
    events: VecDeque<(u64, Frame)>,
    bytes: usize,
    max_bytes: usize,
}

impl ReplayBuffer {
    pub(super) fn new(max_bytes: usize) -> ReplayBuffer {
        ReplayBuffer {
            events: VecDeque::new(),
            bytes: 0,
            max_bytes,
        }
    }

    /// Remembers the event with `sequence`, forgetting the oldest ones that
    /// no longer fit.
    pub(super) fn push(&mut self, sequence: u64, frame: Frame) {
        self.bytes += frame.len();
        self.events.push_back((sequence, frame));
        while self.bytes > self.max_bytes {
            let Some((_, oldest)) = self.events.pop_front() else {
                break;
            };
            self.bytes -= oldest.len();
        }
    }

    /// The events after `sequence` up to `last` (the Session's latest), if
    /// the buffer still holds all of them.
    pub(super) fn since(&self, sequence: u64, last: u64) -> Option<Vec<Frame>> {
        if sequence > last {
            return None;
        }
        if sequence == last {
            return Some(Vec::new());
        }
        let (first, _) = self.events.front()?;
        if sequence + 1 < *first {
            return None;
        }
        Some(
            self.events
                .iter()
                .filter(|(event, _)| *event > sequence)
                .map(|(_, frame)| frame.clone())
                .collect(),
        )
    }
}
