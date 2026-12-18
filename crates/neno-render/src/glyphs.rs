//! The glyph cache: shaped graphemes per style, rasterised glyphs, and
//! procedural sprites, all at the current font size.

use std::collections::HashMap;
use std::sync::Arc;

use cosmic_text::{
    Attrs, AttrsList, CacheKey, Family, FeatureTag, FontFeatures, FontSystem, ShapeLine, Shaping,
    Style, SwashCache, SwashImage, Weight,
};

use crate::sprites;

/// A glyph placed relative to a cell's left edge and baseline.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlacedGlyph {
    pub key: CacheKey,
    pub dx: i32,
    pub dy: i32,
}

/// The most shaped graphemes kept before the cache starts over, which
/// bounds its memory over a long session.
const MAX_SHAPED: usize = 8192;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ShapeKey {
    text: String,
    bold: bool,
    italic: bool,
    span: u32,
}

/// A procedural character and the span it fills, `(char, width, height)`.
type SpriteKey = (char, u32, u32);

pub(crate) struct GlyphCache {
    family: String,
    font_px: f32,
    shaped: HashMap<ShapeKey, Arc<[PlacedGlyph]>>,
    raster: SwashCache,
    sprites: HashMap<SpriteKey, Option<Arc<[u8]>>>,
    stats: CacheStats,
}

/// How often the cache answered from what it kept, and how often it had
/// to shape or rasterise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CacheStats {
    pub shaped_hits: u64,
    pub shaped_misses: u64,
    pub raster_hits: u64,
    pub raster_misses: u64,
}

impl GlyphCache {
    pub fn new(family: String, font_px: f32) -> GlyphCache {
        GlyphCache {
            family,
            font_px,
            shaped: HashMap::new(),
            raster: SwashCache::new(),
            sprites: HashMap::new(),
            stats: CacheStats::default(),
        }
    }

    #[cfg(test)]
    pub fn stats(&self) -> CacheStats {
        self.stats
    }

    /// The glyphs for `text` in a span `span` pixels wide, shaped once per
    /// text and style. A glyph wider than its span (a fallback font's, for
    /// instance) is scaled down to fit and centred.
    pub fn shape(
        &mut self,
        fonts: &mut FontSystem,
        text: &str,
        bold: bool,
        italic: bool,
        span: u32,
    ) -> Arc<[PlacedGlyph]> {
        let key = ShapeKey {
            text: text.to_owned(),
            bold,
            italic,
            span,
        };
        if let Some(glyphs) = self.shaped.get(&key) {
            self.stats.shaped_hits += 1;
            return glyphs.clone();
        }
        self.stats.shaped_misses += 1;
        let glyphs: Arc<[PlacedGlyph]> =
            self.shape_uncached(fonts, text, bold, italic, span).into();
        if self.shaped.len() >= MAX_SHAPED {
            self.shaped.clear();
            self.raster = SwashCache::new();
        }
        self.shaped.insert(key, glyphs.clone());
        glyphs
    }

    fn shape_uncached(
        &self,
        fonts: &mut FontSystem,
        text: &str,
        bold: bool,
        italic: bool,
        span: u32,
    ) -> Vec<PlacedGlyph> {
        let mut features = FontFeatures::new();
        features
            .disable(FeatureTag::CONTEXTUAL_ALTERNATES)
            .disable(FeatureTag::STANDARD_LIGATURES)
            .disable(FeatureTag::CONTEXTUAL_LIGATURES)
            .disable(FeatureTag::DISCRETIONARY_LIGATURES);
        let attrs = Attrs::new()
            .family(Family::Name(&self.family))
            .weight(if bold { Weight::BOLD } else { Weight::NORMAL })
            .style(if italic { Style::Italic } else { Style::Normal })
            .font_features(features);
        let line = ShapeLine::new(fonts, text, &AttrsList::new(&attrs), Shaping::Advanced, 8);

        // Pen positions in em, then scale to the span if too wide.
        let mut raw = Vec::new();
        let mut pen = 0.0f32;
        for span_ in &line.spans {
            for word in &span_.words {
                for g in &word.glyphs {
                    raw.push((g, pen));
                    pen += g.x_advance;
                }
            }
        }
        let advance = pen * self.font_px;
        let span_f = span as f32;
        let (size, offset) = if advance > span_f + 0.5 {
            let size = self.font_px * span_f / advance;
            (size, 0.0)
        } else if advance > 0.0 && advance < span_f * 0.75 {
            // A narrow glyph in a wide cell (a font without the character):
            // centre it.
            (self.font_px, ((span_f - advance) / 2.0).floor())
        } else {
            (self.font_px, 0.0)
        };
        raw.into_iter()
            .map(|(g, pen)| {
                let x = offset + (pen + g.x_offset) * size;
                let y = -g.y_offset * size;
                let (key, dx, dy) = CacheKey::new(
                    g.font_id,
                    g.glyph_id,
                    size,
                    (x, y.trunc()),
                    g.font_weight,
                    g.cache_key_flags,
                );
                PlacedGlyph { key, dx, dy }
            })
            .collect()
    }

    pub fn raster(&mut self, fonts: &mut FontSystem, key: CacheKey) -> Option<&SwashImage> {
        if self.raster.image_cache.contains_key(&key) {
            self.stats.raster_hits += 1;
        } else {
            self.stats.raster_misses += 1;
        }
        self.raster.get_image(fonts, key).as_ref()
    }

    /// The coverage mask for a procedural character, or `None` if `c` is
    /// drawn from the font.
    pub fn sprite(&mut self, c: char, w: u32, h: u32, light: u32) -> Option<Arc<[u8]>> {
        if !sprites::is_sprite(c) {
            return None;
        }
        self.sprites
            .entry((c, w, h))
            .or_insert_with(|| sprites::render(c, w, h, light).map(Into::into))
            .clone()
    }
}
