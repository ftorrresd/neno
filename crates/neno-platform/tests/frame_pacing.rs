//! Frames are capped at the display's refresh rate, hidden windows aren't
//! drawn, and nothing is drawn unless asked for.

use std::time::{Duration, Instant};

use neno_platform::{FramePacer, Pace};

const HZ_60: Duration = Duration::from_nanos(16_666_667);

#[test]
fn the_interval_comes_from_the_refresh_rate() {
    assert_eq!(
        FramePacer::for_refresh_rate(Some(60_000)).interval(),
        Some(HZ_60)
    );
    assert_eq!(
        FramePacer::for_refresh_rate(Some(144_000)).interval(),
        Some(Duration::from_nanos(6_944_444))
    );
    // Unknown refresh rate: 60 Hz.
    assert_eq!(FramePacer::for_refresh_rate(None).interval(), Some(HZ_60));
}

#[test]
fn a_first_request_draws_now() {
    let mut pacer = FramePacer::for_refresh_rate(Some(60_000));
    assert_eq!(pacer.request(Instant::now()), Pace::Now);
}

#[test]
fn requests_right_after_a_frame_wait_for_the_next_refresh() {
    let mut pacer = FramePacer::for_refresh_rate(Some(60_000));
    let t0 = Instant::now();
    pacer.presented(t0);
    let at = t0 + HZ_60;
    assert_eq!(pacer.request(t0 + Duration::from_millis(1)), Pace::At(at));
    // More requests before then make no more frames.
    assert_eq!(pacer.request(t0 + Duration::from_millis(5)), Pace::At(at));
    assert_eq!(pacer.deadline(), Some(at));
    assert!(!pacer.due(t0 + Duration::from_millis(10)));
    assert!(pacer.due(at));
    assert_eq!(pacer.deadline(), None);
}

#[test]
fn requests_after_a_full_interval_draw_now() {
    let mut pacer = FramePacer::for_refresh_rate(Some(60_000));
    let t0 = Instant::now();
    pacer.presented(t0);
    assert_eq!(pacer.request(t0 + HZ_60), Pace::Now);
}

#[test]
fn without_requests_there_is_nothing_to_draw() {
    let mut pacer = FramePacer::for_refresh_rate(Some(60_000));
    let t0 = Instant::now();
    pacer.presented(t0);
    assert_eq!(pacer.deadline(), None);
    assert!(!pacer.due(t0 + Duration::from_secs(10)));
}

#[test]
fn hidden_windows_draw_once_shown_again() {
    let mut pacer = FramePacer::for_refresh_rate(Some(60_000));
    let t0 = Instant::now();
    assert!(!pacer.set_occluded(true));
    assert_eq!(pacer.request(t0), Pace::Hidden);
    assert_eq!(pacer.deadline(), None);
    // Shown again: draw what was asked for while hidden.
    assert!(pacer.set_occluded(false));
    // Nothing asked for while hidden: nothing to draw.
    pacer.presented(t0);
    pacer.set_occluded(true);
    assert!(!pacer.set_occluded(false));
}

#[test]
fn a_compositor_paced_window_is_not_capped_again() {
    // On Wayland the compositor's frame callbacks pace frames.
    let mut pacer = FramePacer::uncapped();
    let t0 = Instant::now();
    pacer.presented(t0);
    assert_eq!(pacer.request(t0), Pace::Now);
}
