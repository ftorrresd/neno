//! When a frame must be put on screen whole, though nothing in it changed.
//!
//! An app presents only what changed since its last frame. That is right
//! while the window keeps what was presented last, but not after the
//! display server asked for a redraw of its own: on X11 without a
//! compositor, a window that was covered and is uncovered gets an Expose
//! and has lost those pixels; a resize, a scale change or a window shown
//! again may have lost them too. winit gives all of those as the same
//! `RedrawRequested` that the app's own requests give, so a redraw the
//! window didn't ask for is taken as one the system asked for.
//!
//! On X11, winit gives one `RedrawRequested` per event-loop pass for any
//! number of requests: an Expose that comes in the same pass as one of
//! neno's own requests can't be told apart. Focus changes, which come
//! with a window on top closing, count as the system's redraw too.

/// Whether the next frame must be presented whole.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Repaint {
    /// A redraw was asked of the display server and hasn't come yet.
    asked: bool,
    /// The next frame goes on screen whole.
    whole: bool,
}

impl Repaint {
    /// The window asked for a redraw.
    pub(crate) fn asked(&mut self) {
        self.asked = true;
    }

    /// Something happened that may have lost what's on screen (a resize,
    /// a scale or focus change, the window shown again).
    pub(crate) fn lost(&mut self) {
        self.whole = true;
    }

    /// A redraw came. If the window didn't ask for it, the system did.
    pub(crate) fn redraw(&mut self) {
        if !std::mem::take(&mut self.asked) {
            self.whole = true;
        }
    }

    /// Whether the frame being presented must go on screen whole; it's
    /// then no longer pending.
    pub(crate) fn take_whole(&mut self) -> bool {
        std::mem::take(&mut self.whole)
    }
}

#[cfg(test)]
mod tests {
    use super::Repaint;

    #[test]
    fn a_redraw_the_window_asked_for_presents_only_what_changed() {
        let mut repaint = Repaint::default();
        repaint.asked();
        repaint.redraw();
        assert!(!repaint.take_whole());
    }

    #[test]
    fn a_redraw_nobody_asked_for_presents_the_whole_frame_once() {
        let mut repaint = Repaint::default();
        repaint.redraw();
        assert!(repaint.take_whole());
        assert!(!repaint.take_whole(), "only the next frame");
    }

    #[test]
    fn an_asked_redraw_after_a_system_one_presents_only_what_changed() {
        let mut repaint = Repaint::default();
        repaint.asked();
        repaint.redraw();
        repaint.redraw();
        assert!(repaint.take_whole());
        repaint.asked();
        repaint.redraw();
        assert!(!repaint.take_whole());
    }

    #[test]
    fn losing_the_screen_presents_the_whole_next_frame_even_when_asked() {
        let mut repaint = Repaint::default();
        repaint.lost();
        repaint.asked();
        repaint.redraw();
        assert!(repaint.take_whole());
    }
}
