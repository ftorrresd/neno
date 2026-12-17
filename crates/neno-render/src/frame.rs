//! The pixel buffer a frame is drawn into, and the drawing primitives.

use neno_vt::Rgb;

/// A rectangle in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl Rect {
    /// A rectangle from its position and size.
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// Whether the rectangle covers no pixels.
    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Whether the point `(x, y)` (in pixels, fractions allowed) lies
    /// inside: left and top edges included, right and bottom excluded.
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= f64::from(self.x)
            && y >= f64::from(self.y)
            && x < f64::from(self.x) + f64::from(self.width)
            && y < f64::from(self.y) + f64::from(self.height)
    }

    /// The part of this rectangle inside `other` (empty if none).
    pub fn intersect(&self, other: Rect) -> Rect {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.width).min(other.x + other.width);
        let y1 = (self.y + self.height).min(other.y + other.height);
        if x1 <= x0 || y1 <= y0 {
            return Rect::new(x0, y0, 0, 0);
        }
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
}

/// A frame: `width × height` pixels, row-major, each `0x00RRGGBB` (the
/// layout softbuffer presents).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
}

impl Frame {
    /// A frame filled with black.
    pub fn new(width: u32, height: u32) -> Frame {
        Frame {
            width,
            height,
            pixels: vec![0; width as usize * height as usize],
        }
    }

    /// A frame with the given pixels (`0x00RRGGBB`, row-major).
    ///
    /// # Panics
    /// If `pixels` doesn't hold `width × height` values.
    pub fn from_pixels(width: u32, height: u32, pixels: Vec<u32>) -> Frame {
        assert_eq!(pixels.len(), width as usize * height as usize);
        Frame {
            width,
            height,
            pixels,
        }
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// All pixels, row-major, `0x00RRGGBB`.
    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// The pixel at `(x, y)`.
    ///
    /// # Panics
    /// If `(x, y)` is outside the frame.
    pub fn pixel(&self, x: u32, y: u32) -> u32 {
        assert!(x < self.width && y < self.height);
        self.pixels[(y * self.width + x) as usize]
    }

    /// Copies `src` into this frame with its top-left corner at `(x, y)`,
    /// cutting what falls outside: how a window's frame takes the
    /// terminal's frame before the widgets are drawn over it.
    pub fn blit(&mut self, src: &Frame, x: u32, y: u32) {
        self.blit_rect(src, Rect::new(0, 0, src.width, src.height), x, y);
    }

    /// Copies the `part` of `src` into this frame at `(x, y)` (only the
    /// damaged rows of a terminal frame, say).
    pub fn blit_rect(&mut self, src: &Frame, part: Rect, x: u32, y: u32) {
        let part = part.intersect(Rect::new(0, 0, src.width, src.height));
        let w = part.width.min(self.width.saturating_sub(x));
        let h = part.height.min(self.height.saturating_sub(y));
        for row in 0..h {
            let from = ((part.y + row) * src.width + part.x) as usize;
            let to = ((y + row) * self.width + x) as usize;
            self.pixels[to..to + w as usize].copy_from_slice(&src.pixels[from..from + w as usize]);
        }
    }

    /// Resizes the frame; its contents become undefined (black).
    pub(crate) fn resize(&mut self, width: u32, height: u32) {
        if self.width != width || self.height != height {
            self.width = width;
            self.height = height;
            self.pixels.clear();
            self.pixels.resize(width as usize * height as usize, 0);
        }
    }

    pub(crate) fn fill(&mut self, color: Rgb) {
        self.pixels.fill(pack(color));
    }

    /// Fills the part of `(x, y, w, h)` that lies inside both the frame and
    /// `clip`.
    pub(crate) fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb, clip: Rect) {
        let Some((x0, y0, x1, y1)) = self.clip(x, y, w, h, clip) else {
            return;
        };
        let c = pack(color);
        for row in y0..y1 {
            let start = (row * self.width + x0) as usize;
            let end = (row * self.width + x1) as usize;
            self.pixels[start..end].fill(c);
        }
    }

    /// Blends `color` over the pixels at `(x, y)` with the coverage in
    /// `mask` (`mask_w` bytes per row), clipped to `clip`.
    pub(crate) fn blend_mask(
        &mut self,
        x: i32,
        y: i32,
        mask: &[u8],
        mask_w: u32,
        color: Rgb,
        clip: Rect,
    ) {
        if mask_w == 0 {
            return;
        }
        let mask_h = (mask.len() / mask_w as usize) as i32;
        let Some((x0, y0, x1, y1)) = self.clip(x, y, mask_w as i32, mask_h, clip) else {
            return;
        };
        for py in y0..y1 {
            let my = (py as i32 - y) as usize;
            for px in x0..x1 {
                let mx = (px as i32 - x) as usize;
                let a = mask[my * mask_w as usize + mx];
                if a != 0 {
                    let d = &mut self.pixels[(py * self.width + px) as usize];
                    *d = blend(*d, color, a);
                }
            }
        }
    }

    /// Blends straight-alpha RGBA pixels (`w` per row) at `(x, y)`.
    pub(crate) fn blend_rgba(&mut self, x: i32, y: i32, rgba: &[u8], w: u32, clip: Rect) {
        if w == 0 {
            return;
        }
        let h = (rgba.len() / (w as usize * 4)) as i32;
        let Some((x0, y0, x1, y1)) = self.clip(x, y, w as i32, h, clip) else {
            return;
        };
        for py in y0..y1 {
            let sy = (py as i32 - y) as usize;
            for px in x0..x1 {
                let sx = (px as i32 - x) as usize;
                let i = (sy * w as usize + sx) * 4;
                let a = rgba[i + 3];
                if a != 0 {
                    let d = &mut self.pixels[(py * self.width + px) as usize];
                    *d = blend(*d, Rgb::new(rgba[i], rgba[i + 1], rgba[i + 2]), a);
                }
            }
        }
    }

    /// The intersection of `(x, y, w, h)` with the frame and `clip`, as
    /// `(x0, y0, x1, y1)` with exclusive ends.
    fn clip(&self, x: i32, y: i32, w: i32, h: i32, clip: Rect) -> Option<(u32, u32, u32, u32)> {
        let cx1 = (clip.x + clip.width).min(self.width) as i64;
        let cy1 = (clip.y + clip.height).min(self.height) as i64;
        let x0 = i64::from(x).max(i64::from(clip.x));
        let y0 = i64::from(y).max(i64::from(clip.y));
        let x1 = (i64::from(x) + i64::from(w)).min(cx1);
        let y1 = (i64::from(y) + i64::from(h)).min(cy1);
        (x0 < x1 && y0 < y1).then_some((x0 as u32, y0 as u32, x1 as u32, y1 as u32))
    }
}

/// `0x00RRGGBB`.
pub(crate) const fn pack(c: Rgb) -> u32 {
    (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32
}

pub(crate) const fn unpack(p: u32) -> Rgb {
    Rgb::new((p >> 16) as u8, (p >> 8) as u8, p as u8)
}

/// `src` over `dst` with coverage `a` (0–255), per channel in sRGB space.
pub(crate) fn blend(dst: u32, src: Rgb, a: u8) -> u32 {
    if a == 255 {
        return pack(src);
    }
    let d = unpack(dst);
    let a = u32::from(a);
    let mix = |s: u8, t: u8| ((u32::from(s) * a + u32::from(t) * (255 - a) + 127) / 255) as u8;
    pack(Rgb::new(mix(src.r, d.r), mix(src.g, d.g), mix(src.b, d.b)))
}

/// `a` mixed towards `b` by `t` (0–255).
pub(crate) fn mix(a: Rgb, b: Rgb, t: u8) -> Rgb {
    unpack(blend(pack(a), b, t))
}
