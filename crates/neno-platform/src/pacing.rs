//! Frame pacing: at most one frame per display refresh, none while the
//! window is hidden, and none unless one was asked for.

use std::time::{Duration, Instant};

/// The default refresh rate when the monitor doesn't report one.
const DEFAULT_MILLIHERTZ: u32 = 60_000;

/// When a requested frame may be drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// Draw now.
    Now,
    /// Draw at this time (the next refresh after the last frame).
    At(Instant),
    /// The window is hidden: draw when it's shown again.
    Hidden,
}

/// Decides when a window may draw its next frame.
///
/// On X11 winit doesn't pace frames, so frames are capped at the monitor's
/// refresh rate here. On Wayland the compositor's frame callbacks pace
/// them (winit holds `RedrawRequested` until the callback), so use
/// [`FramePacer::uncapped`].
#[derive(Clone, Debug)]
pub struct FramePacer {
    interval: Option<Duration>,
    last_present: Option<Instant>,
    deadline: Option<Instant>,
    occluded: bool,
    /// A frame was asked for while hidden.
    wanted_while_hidden: bool,
}

impl FramePacer {
    /// Capped at a monitor's refresh rate in millihertz (60 Hz if unknown).
    pub fn for_refresh_rate(millihertz: Option<u32>) -> FramePacer {
        let mhz = millihertz.filter(|&m| m > 0).unwrap_or(DEFAULT_MILLIHERTZ);
        let nanos = (1_000_000_000_000u64 + u64::from(mhz) / 2) / u64::from(mhz);
        FramePacer::new(Some(Duration::from_nanos(nanos)))
    }

    /// Not capped (the compositor paces frames).
    pub fn uncapped() -> FramePacer {
        FramePacer::new(None)
    }

    fn new(interval: Option<Duration>) -> FramePacer {
        FramePacer {
            interval,
            last_present: None,
            deadline: None,
            occluded: false,
            wanted_while_hidden: false,
        }
    }

    /// The shortest time between two frames, if capped.
    pub fn interval(&self) -> Option<Duration> {
        self.interval
    }

    /// Asks for a frame at `now`.
    pub fn request(&mut self, now: Instant) -> Pace {
        if self.occluded {
            self.wanted_while_hidden = true;
            return Pace::Hidden;
        }
        if let Some(deadline) = self.deadline {
            return Pace::At(deadline);
        }
        match (self.interval, self.last_present) {
            (Some(interval), Some(last)) if now < last + interval => {
                let at = last + interval;
                self.deadline = Some(at);
                Pace::At(at)
            }
            _ => Pace::Now,
        }
    }

    /// A frame was presented at `now`.
    pub fn presented(&mut self, now: Instant) {
        self.last_present = Some(now);
        self.wanted_while_hidden = false;
    }

    /// When a delayed frame is due, if one is.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Whether the delayed frame is due at `now`; if so it's no longer
    /// pending and should be drawn.
    pub fn due(&mut self, now: Instant) -> bool {
        match self.deadline {
            Some(deadline) if now >= deadline => {
                self.deadline = None;
                true
            }
            _ => false,
        }
    }

    /// Records that the window became hidden or visible. Returns whether a
    /// frame should be drawn now (one was asked for while hidden).
    pub fn set_occluded(&mut self, occluded: bool) -> bool {
        self.occluded = occluded;
        if occluded {
            self.deadline = None;
            return false;
        }
        std::mem::take(&mut self.wanted_while_hidden)
    }
}
