//! xterm's default 256-colour palette, which every Theme starts from.

use crate::rgb::Rgb;

/// xterm's defaults for the 16 named colours (its `XTerm-col.ad`).
const NAMED: [Rgb; 16] = [
    Rgb::new(0x00, 0x00, 0x00),
    Rgb::new(0xcd, 0x00, 0x00),
    Rgb::new(0x00, 0xcd, 0x00),
    Rgb::new(0xcd, 0xcd, 0x00),
    Rgb::new(0x00, 0x00, 0xee),
    Rgb::new(0xcd, 0x00, 0xcd),
    Rgb::new(0x00, 0xcd, 0xcd),
    Rgb::new(0xe5, 0xe5, 0xe5),
    Rgb::new(0x7f, 0x7f, 0x7f),
    Rgb::new(0xff, 0x00, 0x00),
    Rgb::new(0x00, 0xff, 0x00),
    Rgb::new(0xff, 0xff, 0x00),
    Rgb::new(0x5c, 0x5c, 0xff),
    Rgb::new(0xff, 0x00, 0xff),
    Rgb::new(0x00, 0xff, 0xff),
    Rgb::new(0xff, 0xff, 0xff),
];

/// The full xterm palette: the 16 named colours, the 6×6×6 colour cube
/// (16–231) and the 24-step grey ramp (232–255).
pub const PALETTE: [Rgb; 256] = {
    let mut palette = [Rgb::BLACK; 256];
    let mut i = 0;
    while i < 16 {
        palette[i] = NAMED[i];
        i += 1;
    }
    const fn level(n: usize) -> u8 {
        if n == 0 { 0 } else { (55 + 40 * n) as u8 }
    }
    while i < 232 {
        let n = i - 16;
        palette[i] = Rgb::new(level(n / 36), level((n / 6) % 6), level(n % 6));
        i += 1;
    }
    while i < 256 {
        let grey = (8 + 10 * (i - 232)) as u8;
        palette[i] = Rgb::new(grey, grey, grey);
        i += 1;
    }
    palette
};
