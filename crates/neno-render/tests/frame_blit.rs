//! Copying one frame into another: the terminal's frame goes into the
//! window's frame below the title bar.

use neno_render::{Frame, Rect};

#[test]
fn a_frame_is_copied_at_an_offset_and_cut_at_the_edges() {
    let src = Frame::from_pixels(2, 2, vec![1, 2, 3, 4]);
    let mut dst = Frame::new(3, 3);
    dst.blit(&src, 1, 1);
    assert_eq!(dst.pixels(), &[0, 0, 0, 0, 1, 2, 0, 3, 4]);

    let mut small = Frame::new(2, 2);
    small.blit(&src, 1, 0);
    assert_eq!(small.pixels(), &[0, 1, 0, 3]);
}

#[test]
fn part_of_a_frame_is_copied() {
    let src = Frame::from_pixels(3, 2, vec![1, 2, 3, 4, 5, 6]);
    let mut dst = Frame::new(3, 2);
    dst.blit_rect(&src, Rect::new(1, 1, 2, 1), 0, 0);
    assert_eq!(dst.pixels(), &[5, 6, 0, 0, 0, 0]);
}
