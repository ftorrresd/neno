//! 8-bit sRGB colours and the colour maths Themes need.
//!
//! This file is self-contained: `build.rs` includes it too.

use std::fmt;

/// An 8-bit sRGB colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);
    pub const WHITE: Rgb = Rgb::new(0xff, 0xff, 0xff);

    pub const fn new(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    /// Parses `#rrggbb` (either case). Anything else is `None`.
    pub fn from_hex(text: &str) -> Option<Rgb> {
        let digits = text.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let channel = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
        Some(Rgb::new(channel(0)?, channel(2)?, channel(4)?))
    }

    /// WCAG 2 relative luminance, from 0 (black) to 1 (white).
    pub fn relative_luminance(self) -> f64 {
        fn linear(c: u8) -> f64 {
            let c = f64::from(c) / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }

    /// WCAG 2 contrast ratio against `other`, from 1 to 21.
    pub fn contrast_ratio(self, other: Rgb) -> f64 {
        let (a, b) = (self.relative_luminance(), other.relative_luminance());
        let (lighter, darker) = if a > b { (a, b) } else { (b, a) };
        (lighter + 0.05) / (darker + 0.05)
    }

    /// The brightness Ghostty uses to sort themes into light and dark: the
    /// Rec. 709 weights applied to the sRGB channels as stored, from 0 to 1.
    pub fn brightness(self) -> f64 {
        (0.2126 * f64::from(self.r) + 0.7152 * f64::from(self.g) + 0.0722 * f64::from(self.b))
            / 255.0
    }

    /// The colour `amount` of the way from `self` to `other`
    /// (0 is `self`, 1 is `other`).
    pub fn mix(self, other: Rgb, amount: f64) -> Rgb {
        let channel = |a: u8, b: u8| {
            let (a, b) = (f64::from(a), f64::from(b));
            (a + (b - a) * amount).round().clamp(0.0, 255.0) as u8
        };
        Rgb::new(
            channel(self.r, other.r),
            channel(self.g, other.g),
            channel(self.b, other.b),
        )
    }

    /// This colour with its lightness changed as little as needed to reach
    /// `minimum` contrast against `background`. Hue and saturation stay.
    ///
    /// Lighter text gets lighter and darker text darker, unless only the
    /// other way can reach the contrast. Black or white always reaches
    /// 4.5:1, so for any `minimum` up to that the result reaches it.
    pub fn with_contrast_against(self, background: Rgb, minimum: f64) -> Rgb {
        if self.contrast_ratio(background) >= minimum {
            return self;
        }
        let (hue, saturation, lightness) = self.to_hsl();
        let lighter_first = self.relative_luminance() >= background.relative_luminance();
        for lighter in [lighter_first, !lighter_first] {
            let extreme = if lighter { 1.0 } else { 0.0 };
            if Rgb::from_hsl(hue, saturation, extreme).contrast_ratio(background) < minimum {
                continue;
            }
            // `failing` never reaches the contrast, `passing` always does.
            let (mut failing, mut passing) = (lightness, extreme);
            for _ in 0..40 {
                let middle = (failing + passing) / 2.0;
                if Rgb::from_hsl(hue, saturation, middle).contrast_ratio(background) >= minimum {
                    passing = middle;
                } else {
                    failing = middle;
                }
            }
            return Rgb::from_hsl(hue, saturation, passing);
        }
        if Rgb::WHITE.contrast_ratio(background) >= Rgb::BLACK.contrast_ratio(background) {
            Rgb::WHITE
        } else {
            Rgb::BLACK
        }
    }

    /// Hue (degrees), saturation and lightness (both 0 to 1).
    pub fn to_hsl(self) -> (f64, f64, f64) {
        let (r, g, b) = (
            f64::from(self.r) / 255.0,
            f64::from(self.g) / 255.0,
            f64::from(self.b) / 255.0,
        );
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let lightness = (max + min) / 2.0;
        let delta = max - min;
        if delta == 0.0 {
            return (0.0, 0.0, lightness);
        }
        let saturation = delta / (1.0 - (2.0 * lightness - 1.0).abs());
        let hue = if max == r {
            60.0 * ((g - b) / delta).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / delta + 2.0)
        } else {
            60.0 * ((r - g) / delta + 4.0)
        };
        (hue, saturation, lightness)
    }

    /// The colour with the given hue (degrees), saturation and lightness.
    pub fn from_hsl(hue: f64, saturation: f64, lightness: f64) -> Rgb {
        let lightness = lightness.clamp(0.0, 1.0);
        let saturation = saturation.clamp(0.0, 1.0);
        let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
        let h = hue.rem_euclid(360.0) / 60.0;
        let x = chroma * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
        let (r, g, b) = match h as u32 {
            0 => (chroma, x, 0.0),
            1 => (x, chroma, 0.0),
            2 => (0.0, chroma, x),
            3 => (0.0, x, chroma),
            4 => (x, 0.0, chroma),
            _ => (chroma, 0.0, x),
        };
        let m = lightness - chroma / 2.0;
        let channel = |c: f64| ((c + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        Rgb::new(channel(r), channel(g), channel(b))
    }
}

impl fmt::Display for Rgb {
    /// `#rrggbb`, lower case.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}
