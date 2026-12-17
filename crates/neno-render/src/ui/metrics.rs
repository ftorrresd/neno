//! Logical pixels to physical pixels.

/// `lp` logical pixels at display scale `scale`, rounded to whole physical
/// pixels so edges stay sharp.
pub(crate) fn px(lp: f64, scale: f64) -> u32 {
    (lp * scale).round().max(0.0) as u32
}

/// A hairline: one physical pixel per whole step of scale, at least one.
pub(crate) fn line(scale: f64) -> u32 {
    scale.round().max(1.0) as u32
}
