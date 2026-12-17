//! Drawing for the widget kit: UI text (shaped with cosmic-text in the
//! embedded font, ellipsised or wrapped to a width) and anti-aliased
//! shapes (rounded rectangles, circles, lines) into a [`Frame`].

use std::collections::HashMap;
use std::sync::Arc;

use cosmic_text::{
    Attrs, AttrsList, Family, FeatureTag, FontFeatures, Hinting, LayoutGlyph, ShapeLine, Shaping,
    SwashCache, SwashContent, Weight, Wrap, fontdb,
};
use neno_vt::Rgb;

use crate::fonts::{EMBEDDED_FAMILY, Fonts};
use crate::frame::{Frame, Rect};

use super::metrics::px;

/// The UI text size in logical pixels.
const TEXT_SIZE: f64 = 13.0;
/// Shaped strings kept before the cache starts over.
const MAX_SHAPED: usize = 2048;

/// A shaped line of text: glyphs with pixel positions from the line's
/// start, and its width.
#[derive(Debug)]
pub(crate) struct Shaped {
    glyphs: Vec<LayoutGlyph>,
    pub width: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ShapeKey {
    text: String,
    bold: bool,
    marked: Vec<usize>,
}

/// Draws the widget kit: owns the UI fonts, their caches and the display
/// scale. One per window.
pub struct UiPainter {
    fonts: Fonts,
    scale: f64,
    font_px: f32,
    line_height: u32,
    ascent: i32,
    shaped: HashMap<ShapeKey, Arc<Shaped>>,
    raster: SwashCache,
}

impl UiPainter {
    /// A painter drawing UI text in the embedded font from `fonts`, for a
    /// display with this scale factor.
    pub fn new(fonts: Fonts, scale: f64) -> UiPainter {
        let mut painter = UiPainter {
            fonts,
            scale,
            font_px: 0.0,
            line_height: 0,
            ascent: 0,
            shaped: HashMap::new(),
            raster: SwashCache::new(),
        };
        painter.reload();
        painter
    }

    /// The display scale factor.
    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// Changes the display scale factor; caches start over.
    pub fn set_scale(&mut self, scale: f64) {
        if scale != self.scale {
            self.scale = scale;
            self.reload();
        }
    }

    /// `lp` logical pixels in physical pixels at the current scale.
    pub(crate) fn px(&self, lp: f64) -> u32 {
        px(lp, self.scale)
    }

    /// The height of one line of UI text.
    pub(crate) fn line_height(&self) -> u32 {
        self.line_height
    }

    fn reload(&mut self) {
        self.font_px = (TEXT_SIZE * self.scale) as f32;
        self.shaped.clear();
        self.raster = SwashCache::new();
        let query = fontdb::Query {
            families: &[fontdb::Family::Name(EMBEDDED_FAMILY)],
            weight: fontdb::Weight::NORMAL,
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
        };
        let font = self
            .fonts
            .system
            .db()
            .query(&query)
            .and_then(|id| self.fonts.system.get_font(id, Weight::NORMAL));
        let (ascent, descent) = match font {
            Some(font) => {
                let m = font.as_swash().metrics(&[]).scale(self.font_px);
                (m.ascent, m.descent)
            }
            None => (self.font_px * 0.8, self.font_px * 0.2),
        };
        self.line_height = (ascent + descent).ceil().max(1.0) as u32;
        self.ascent = ascent.round() as i32;
    }

    /// `text` shaped in one line. `marked` byte offsets are bold.
    pub(crate) fn shape(&mut self, text: &str, bold: bool, marked: &[usize]) -> Arc<Shaped> {
        let key = ShapeKey {
            text: text.to_owned(),
            bold,
            marked: marked.to_vec(),
        };
        if let Some(shaped) = self.shaped.get(&key) {
            return shaped.clone();
        }
        let list = self.attrs(text, bold, marked);
        let line = ShapeLine::new(&mut self.fonts.system, text, &list, Shaping::Advanced, 4);
        let shaped = line
            .layout(
                self.font_px,
                None,
                Wrap::None,
                None,
                None,
                Hinting::Disabled,
            )
            .into_iter()
            .next()
            .map_or(
                Shaped {
                    glyphs: Vec::new(),
                    width: 0.0,
                },
                |l| Shaped {
                    glyphs: l.glyphs,
                    width: l.w,
                },
            );
        let shaped = Arc::new(shaped);
        if self.shaped.len() >= MAX_SHAPED {
            self.shaped.clear();
        }
        self.shaped.insert(key, shaped.clone());
        shaped
    }

    /// The width of `text` in pixels, rounded up.
    pub(crate) fn text_width(&mut self, text: &str, bold: bool) -> u32 {
        self.shape(text, bold, &[]).width.ceil() as u32
    }

    /// Splits `text` into lines no wider than `width`: at its line breaks,
    /// then between words (or inside a word too long for a line).
    pub(crate) fn wrap(&mut self, text: &str, width: u32) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            if paragraph.is_empty() {
                lines.push(String::new());
                continue;
            }
            let list = self.attrs(paragraph, false, &[]);
            let line = ShapeLine::new(
                &mut self.fonts.system,
                paragraph,
                &list,
                Shaping::Advanced,
                4,
            );
            let laid = line.layout(
                self.font_px,
                Some(width.max(1) as f32),
                Wrap::WordOrGlyph,
                None,
                None,
                Hinting::Disabled,
            );
            for l in laid {
                let start = l.glyphs.iter().map(|g| g.start).min().unwrap_or(0);
                let end = l.glyphs.iter().map(|g| g.end).max().unwrap_or(start);
                lines.push(paragraph[start..end].trim_end().to_owned());
            }
        }
        lines
    }

    /// Draws one line of text with its top at `top` and its left edge at
    /// `x`, cut with an ellipsis to `max_width`, clipped to `clip`.
    /// Returns the width drawn.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn text(
        &mut self,
        frame: &mut Frame,
        x: i32,
        top: i32,
        text: &str,
        style: TextStyle<'_>,
        max_width: u32,
        clip: Rect,
    ) -> u32 {
        let shaped = self.shape(text, style.bold, style.marked);
        let baseline = top + self.ascent;
        if shaped.width <= max_width as f32 + 0.5 {
            self.glyphs(frame, x, baseline, &shaped.glyphs, style.color, clip);
            return shaped.width.ceil() as u32;
        }
        let ellipsis = self.shape("…", style.bold, &[]);
        let room = max_width as f32 - ellipsis.width;
        let mut cut = shaped
            .glyphs
            .iter()
            .position(|g| g.x + g.w > room)
            .unwrap_or(shaped.glyphs.len());
        // Don't split a cluster, and don't leave a space before the
        // ellipsis.
        if let Some(g) = shaped.glyphs.get(cut) {
            let start = g.start;
            while cut > 0 && shaped.glyphs[cut - 1].start == start {
                cut -= 1;
            }
        }
        while cut > 0 {
            let g = &shaped.glyphs[cut - 1];
            if !text
                .get(g.start..g.end)
                .is_some_and(|s| s.trim().is_empty())
            {
                break;
            }
            cut -= 1;
        }
        let kept = &shaped.glyphs[..cut];
        self.glyphs(frame, x, baseline, kept, style.color, clip);
        let end = kept.last().map_or(0.0, |g| g.x + g.w);
        let ex = x + end.round() as i32;
        self.glyphs(frame, ex, baseline, &ellipsis.glyphs, style.color, clip);
        (end + ellipsis.width).ceil() as u32
    }

    /// Draws one line of text centred vertically in `rect`, starting at
    /// its left edge and cut to its width.
    pub(crate) fn text_in(
        &mut self,
        frame: &mut Frame,
        rect: Rect,
        text: &str,
        style: TextStyle<'_>,
        clip: Rect,
    ) -> u32 {
        let top = rect.y as i32 + (rect.height as i32 - self.line_height as i32) / 2;
        self.text(
            frame,
            rect.x as i32,
            top,
            text,
            style,
            rect.width,
            clip.intersect(rect),
        )
    }

    fn glyphs(
        &mut self,
        frame: &mut Frame,
        x: i32,
        baseline: i32,
        glyphs: &[LayoutGlyph],
        color: Rgb,
        clip: Rect,
    ) {
        for g in glyphs {
            let p = g.physical((x as f32, baseline as f32), 1.0);
            let Some(image) = self
                .raster
                .get_image(&mut self.fonts.system, p.cache_key)
                .as_ref()
            else {
                continue;
            };
            let gx = p.x + image.placement.left;
            let gy = p.y - image.placement.top;
            let w = image.placement.width;
            match image.content {
                SwashContent::Mask => frame.blend_mask(gx, gy, &image.data, w, color, clip),
                SwashContent::Color => frame.blend_rgba(gx, gy, &image.data, w, clip),
                SwashContent::SubpixelMask => {}
            }
        }
    }

    fn attrs(&self, text: &str, bold: bool, marked: &[usize]) -> AttrsList {
        let mut features = FontFeatures::new();
        features
            .disable(FeatureTag::CONTEXTUAL_ALTERNATES)
            .disable(FeatureTag::STANDARD_LIGATURES)
            .disable(FeatureTag::CONTEXTUAL_LIGATURES)
            .disable(FeatureTag::DISCRETIONARY_LIGATURES);
        let base = Attrs::new()
            .family(Family::Name(EMBEDDED_FAMILY))
            .weight(if bold { Weight::BOLD } else { Weight::NORMAL })
            .font_features(features);
        let strong = base.clone().weight(Weight::BOLD);
        let mut list = AttrsList::new(&base);
        for &at in marked {
            if let Some(c) = text.get(at..).and_then(|s| s.chars().next()) {
                list.add_span(at..at + c.len_utf8(), &strong);
            }
        }
        list
    }
}

/// How a run of UI text looks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TextStyle<'a> {
    pub color: Rgb,
    pub bold: bool,
    /// Byte offsets drawn bold.
    pub marked: &'a [usize],
}

impl TextStyle<'_> {
    pub(crate) fn plain(color: Rgb) -> TextStyle<'static> {
        TextStyle {
            color,
            bold: false,
            marked: &[],
        }
    }

    pub(crate) fn bold(color: Rgb) -> TextStyle<'static> {
        TextStyle {
            color,
            bold: true,
            marked: &[],
        }
    }
}

/// Which corners of a rectangle are rounded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Corners {
    All,
    Top,
}

/// Fills `rect` with rounded corners of radius `r`, anti-aliased.
pub(crate) fn round_rect(
    frame: &mut Frame,
    rect: Rect,
    r: u32,
    corners: Corners,
    color: Rgb,
    clip: Rect,
) {
    let r = r.min(rect.width / 2).min(rect.height / 2);
    if r == 0 {
        fill(frame, rect, color, clip);
        return;
    }
    // The middle band and the two side bands without corners.
    let (x, y, w, h) = (rect.x, rect.y, rect.width, rect.height);
    let bottom_r = if corners == Corners::All { r } else { 0 };
    fill(frame, Rect::new(x + r, y, w - 2 * r, h), color, clip);
    fill(frame, Rect::new(x, y + r, r, h - r - bottom_r), color, clip);
    fill(
        frame,
        Rect::new(x + w - r, y + r, r, h - r - bottom_r),
        color,
        clip,
    );
    let rf = r as f32;
    let mut corner = |cx: u32, cy: u32, ox: f32, oy: f32| {
        coverage(frame, Rect::new(cx, cy, r, r), color, clip, |px, py| {
            let d = ((px - ox).powi(2) + (py - oy).powi(2)).sqrt();
            (rf + 0.5 - d).clamp(0.0, 1.0)
        });
    };
    corner(x, y, (x + r) as f32, (y + r) as f32);
    corner(x + w - r, y, (x + w - r) as f32, (y + r) as f32);
    if corners == Corners::All {
        corner(x, y + h - r, (x + r) as f32, (y + h - r) as f32);
        corner(x + w - r, y + h - r, (x + w - r) as f32, (y + h - r) as f32);
    }
}

/// Outlines `rect` with rounded corners, `t` pixels thick, inside the
/// rectangle.
pub(crate) fn round_rect_outline(
    frame: &mut Frame,
    rect: Rect,
    r: u32,
    t: u32,
    color: Rgb,
    clip: Rect,
) {
    let (x0, y0) = (rect.x as f32, rect.y as f32);
    let (x1, y1) = ((rect.x + rect.width) as f32, (rect.y + rect.height) as f32);
    let r = (r as f32)
        .min(rect.width as f32 / 2.0)
        .min(rect.height as f32 / 2.0);
    let t = t as f32;
    coverage(frame, rect, color, clip, |px, py| {
        // Signed distance to the rounded rectangle (negative inside).
        let qx = (x0 + r - px).max(px - (x1 - r)).max(0.0);
        let qy = (y0 + r - py).max(py - (y1 - r)).max(0.0);
        let outside = (qx * qx + qy * qy).sqrt() - r;
        let inner_x = (x0 + r - px).max(px - (x1 - r));
        let inner_y = (y0 + r - py).max(py - (y1 - r));
        let inside = inner_x.max(inner_y).min(0.0);
        let d = outside + inside;
        // Coverage of the band -t..0.
        let a = (0.5 - d).clamp(0.0, 1.0) * (d + t + 0.5).clamp(0.0, 1.0);
        a
    });
}

/// A filled circle.
pub(crate) fn circle(frame: &mut Frame, cx: f32, cy: f32, radius: f32, color: Rgb, clip: Rect) {
    let x0 = (cx - radius - 1.0).floor().max(0.0) as u32;
    let y0 = (cy - radius - 1.0).floor().max(0.0) as u32;
    let size = (2.0 * radius + 3.0).ceil() as u32;
    coverage(
        frame,
        Rect::new(x0, y0, size, size),
        color,
        clip,
        |px, py| {
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            (radius + 0.5 - d).clamp(0.0, 1.0)
        },
    );
}

/// A straight line `t` pixels thick with round-ish ends, anti-aliased.
pub(crate) fn line(
    frame: &mut Frame,
    from: (f32, f32),
    to: (f32, f32),
    t: f32,
    color: Rgb,
    clip: Rect,
) {
    let pad = t + 1.0;
    let x0 = (from.0.min(to.0) - pad).floor().max(0.0) as u32;
    let y0 = (from.1.min(to.1) - pad).floor().max(0.0) as u32;
    let x1 = (from.0.max(to.0) + pad).ceil() as u32;
    let y1 = (from.1.max(to.1) + pad).ceil() as u32;
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let len2 = (dx * dx + dy * dy).max(f32::EPSILON);
    coverage(
        frame,
        Rect::new(x0, y0, x1 - x0, y1 - y0),
        color,
        clip,
        |px, py| {
            let s = (((px - from.0) * dx + (py - from.1) * dy) / len2).clamp(0.0, 1.0);
            let (nx, ny) = (from.0 + s * dx, from.1 + s * dy);
            let d = ((px - nx).powi(2) + (py - ny).powi(2)).sqrt();
            (t / 2.0 + 0.5 - d).clamp(0.0, 1.0)
        },
    );
}

/// Fills a rectangle.
pub(crate) fn fill(frame: &mut Frame, rect: Rect, color: Rgb, clip: Rect) {
    frame.fill_rect(
        rect.x as i32,
        rect.y as i32,
        rect.width as i32,
        rect.height as i32,
        color,
        clip,
    );
}

/// Mixes every pixel of `rect` `amount` (0–255) of the way towards
/// `color`: the dimming behind a modal dialog.
pub(crate) fn tint(frame: &mut Frame, rect: Rect, color: Rgb, amount: u8, clip: Rect) {
    let mask = vec![amount; rect.width as usize * rect.height as usize];
    frame.blend_mask(rect.x as i32, rect.y as i32, &mask, rect.width, color, clip);
}

/// Blends `color` over `rect` with the coverage `f(x, y)` of each pixel
/// centre gives (0 to 1).
fn coverage(frame: &mut Frame, rect: Rect, color: Rgb, clip: Rect, f: impl Fn(f32, f32) -> f32) {
    if rect.is_empty() {
        return;
    }
    let mut mask = Vec::with_capacity(rect.width as usize * rect.height as usize);
    for y in rect.y..rect.y + rect.height {
        for x in rect.x..rect.x + rect.width {
            let a = f(x as f32 + 0.5, y as f32 + 0.5);
            mask.push((a * 255.0).round() as u8);
        }
    }
    frame.blend_mask(rect.x as i32, rect.y as i32, &mask, rect.width, color, clip);
}
