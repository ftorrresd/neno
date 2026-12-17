//! The golden-image harness: a matching frame passes; a missing or
//! different image fails and leaves the actual frame and a diff to look at.

use std::path::PathBuf;

use neno_render::Frame;
use neno_render::golden::{self, GoldenError};

fn dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn updating() -> bool {
    std::env::var_os(golden::UPDATE_ENV).is_some()
}

#[test]
fn png_round_trip_keeps_every_pixel() {
    let dir = dir("golden-round-trip");
    let frame = Frame::from_pixels(
        3,
        2,
        vec![0x000000, 0xffffff, 0x123456, 0xff0000, 0x00ff00, 0x0000ff],
    );
    golden::write_png(&dir.join("f.png"), &frame).unwrap();
    assert_eq!(golden::read_png(&dir.join("f.png")).unwrap(), frame);
}

#[test]
fn a_missing_image_fails() {
    if updating() {
        return;
    }
    let dir = dir("golden-missing");
    let err = golden::check(&dir, "nothing", &Frame::new(2, 2)).unwrap_err();
    assert!(matches!(err, GoldenError::Missing(_)), "{err}");
}

#[test]
fn a_different_frame_fails_and_leaves_actual_and_diff_images() {
    if updating() {
        return;
    }
    let dir = dir("golden-different");
    let expected = Frame::from_pixels(2, 2, vec![0x111111; 4]);
    golden::write_png(&dir.join("scene.png"), &expected).unwrap();
    assert!(golden::check(&dir, "scene", &expected).is_ok());

    let actual = Frame::from_pixels(2, 2, vec![0x111111, 0x111111, 0x111111, 0xabcdef]);
    let err = golden::check(&dir, "scene", &actual).unwrap_err();
    match err {
        GoldenError::Pixels { count, first, .. } => assert_eq!((count, first), (1, (1, 1))),
        other => panic!("{other}"),
    }
    assert_eq!(
        golden::read_png(&dir.join("scene.actual.png")).unwrap(),
        actual
    );
    let diff = golden::read_png(&dir.join("scene.diff.png")).unwrap();
    assert_eq!(diff.pixel(1, 1), 0xff00ff);

    // A frame of another size fails too.
    let err = golden::check(&dir, "scene", &Frame::new(3, 2)).unwrap_err();
    assert!(matches!(err, GoldenError::Size { .. }), "{err}");
}
