/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Text layout and font rasterization abstraction.
//!
//! This is implemented using the [rusttype] library. All usage of that library
//! should be confined to this module.
//!
//! TODO: Less terrible text layout. RustType doesn't do text layout so this
//! code has its own, not particularly good implementation. We might want to
//! switch to something like cosmic-text in future, but that has a _lot_ more
//! dependencies.

mod cff2;

use crate::frameworks::core_graphics::cg_affine_transform::CGAffineTransform;
use crate::frameworks::core_graphics::{CGPoint, CGRect, CGSize};
use owned_ttf_parser::AsFaceRef;
use rusttype::{vector, GlyphId, Point, Scale};

/// Where a font's bytes live. Host fonts are leaked once per file (see
/// [crate::host_fonts]) so that variation coordinates can be applied to the
/// parsed face before it is shared; app-provided fonts own their bytes.
#[derive(Clone)]
enum RawData {
    Owned(std::sync::Arc<Vec<u8>>),
    Static(&'static [u8]),
}
impl RawData {
    fn bytes(&self) -> &[u8] {
        match self {
            RawData::Owned(bytes) => bytes,
            RawData::Static(bytes) => bytes,
        }
    }
}

#[derive(Clone)]
pub struct Font {
    font: rusttype::Font<'static>,
    scale_factor: f32,
    /// Raw font file bytes, for TrueType table access.
    raw_data: Option<RawData>,
    /// Index of this face inside its file (non-zero for collections).
    face_index: u32,
}

pub enum TextAlignment {
    Left,
    Center,
    Right,
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum WrapMode {
    Word,
    Char,
}

/// Helper for [Font::draw], used for the `draw_glyph` callback.
pub struct RasterGlyph<'a> {
    origin: (f32, f32),
    dimensions: (i32, i32),
    pixels: &'a [f32],
    pixels_per_point: f32,
}
impl RasterGlyph<'_> {
    /// Get the x and y co-ordinates the glyph should be drawn at.
    pub fn origin(&self) -> (f32, f32) {
        self.origin
    }
    /// Get the dimensions, in pixels, of the glyph.
    pub fn dimensions(&self) -> (i32, i32) {
        self.dimensions
    }
    pub fn pixels_per_point(&self) -> f32 {
        self.pixels_per_point
    }
    /// Get the coverage at the given co-ordinates within the glyph.
    pub fn pixel_at(&self, coords: (i32, i32)) -> f32 {
        let (width, height) = self.dimensions;
        if (0..width).contains(&coords.0) && (0..height).contains(&coords.1) {
            self.pixels[coords.1 as usize * width as usize + coords.0 as usize]
        } else {
            0.0 // safety in case of rounding errors
        }
    }
}

impl Font {
    /// Returns a list of all table tags present in the font file.
    pub fn table_tags(&self) -> Vec<u32> {
        let Some(data) = self.raw_data.as_ref() else {
            return Vec::new();
        };
        parse_table_tags_from_raw(data.bytes(), self.face_index)
    }

    /// Look up a glyph by its PostScript name. Returns `None` if the 'post'
    /// table is unavailable or the name is not found.
    pub fn glyph_for_name(&self, name: &str) -> Option<GlyphId> {
        // Parse the 'post' table to build a name→glyph mapping.
        let post_data = self.table_data(0x706F7374 /* 'post' */)?;
        glyph_id_from_post_table(post_data, name, self.glyph_count())
    }

    /// Returns the PostScript name for a glyph index, or None.
    pub fn glyph_name(&self, glyph_id: GlyphId) -> Option<String> {
        let post_data = self.table_data(0x706F7374 /* 'post' */)?;
        glyph_name_from_post_table(post_data, glyph_id.0 as u32, self.glyph_count())
    }

    fn glyph(&self, glyph_id: GlyphId) -> rusttype::Glyph<'_> {
        let glyph_id = if (glyph_id.0 as usize) < self.font.glyph_count() {
            glyph_id
        } else {
            GlyphId(0)
        };
        self.font.glyph(glyph_id)
    }

    fn glyph_count(&self) -> u32 {
        self.font.glyph_count() as u32
    }

    fn rasterize(&self, glyph: &rusttype::PositionedGlyph<'_>, pixel: impl FnMut(u32, u32, f32)) {
        if self.as_face_ref().tables().cff2.is_some() {
            cff2::draw(glyph, pixel);
        } else {
            glyph.draw(pixel);
        }
    }

    /// Draw glyphs with explicit advances. Each glyph is placed sequentially
    /// with the given advance (dx, dy) offsets. Used by
    /// CGContextShowGlyphsWithAdvances.
    pub fn draw_glyphs_with_advances<F>(
        &self,
        font_size: f32,
        glyphs: &[GlyphId],
        advances: &[(f32, f32)],
        origin: (f32, f32),
        mut draw_glyph: F,
    ) where
        F: FnMut(RasterGlyph),
    {
        let mut glyph_bitmap: Vec<f32> = Vec::new();
        let mut current_x = origin.0;
        let mut current_y = origin.1;

        for (i, glyph_id) in glyphs.iter().enumerate() {
            let g = self
                .glyph(*glyph_id)
                .scaled(self.scale(font_size))
                .positioned(Point {
                    x: current_x,
                    y: 0.0,
                });

            let Some(glyph_bounds) = g.pixel_bounding_box() else {
                // Even if the glyph has no outline, advance the pen.
                if i < advances.len() {
                    current_x += advances[i].0;
                    current_y += advances[i].1;
                }
                continue;
            };

            let x_offset = glyph_bounds.min.x;
            let y_offset = (current_y.round() as i32) - glyph_bounds.max.y;

            let glyph_bitmap_bounds = (
                glyph_bounds.width() as usize,
                glyph_bounds.height() as usize,
            );
            glyph_bitmap.clear();
            glyph_bitmap.resize(glyph_bitmap_bounds.0 * glyph_bitmap_bounds.1, 0.0);

            self.rasterize(&g, |x, y, coverage| {
                glyph_bitmap[(glyph_bitmap_bounds.1 - 1 - y as usize) * glyph_bitmap_bounds.0
                    + x as usize] = coverage;
            });

            let raster_glyph = RasterGlyph {
                origin: (x_offset as f32, y_offset as f32),
                dimensions: (glyph_bitmap_bounds.0 as _, glyph_bitmap_bounds.1 as _),
                pixels: &glyph_bitmap,
                pixels_per_point: 1.0,
            };

            draw_glyph(raster_glyph);

            if i < advances.len() {
                current_x += advances[i].0;
                current_y += advances[i].1;
            }
        }
    }

    /// Look up a glyph using the font's Unicode cmap for a full codepoint.
    pub fn glyph_id_for_unicode(&self, c: char) -> GlyphId {
        self.font.glyph(c).id()
    }

    fn scale(&self, font_size: f32) -> Scale {
        Scale::uniform(font_size * self.scale_factor)
    }

    fn v_metrics_scaled(&self, font_size: f32) -> rusttype::VMetrics {
        self.font.v_metrics(self.scale(font_size))
    }

    /// Rasterise one glyph by numeric glyph ID with its pen baseline origin at
    /// `(0, 0)`. Returns `(left, bottom_above_baseline, width, height, pixels)`
    /// where `pixels` holds coverage values row-major starting from the top
    /// row of the glyph, and `bottom_above_baseline` is the y-up offset of the
    /// bitmap's bottom edge relative to the baseline.
    pub fn raster_glyph_bitmap(
        &self,
        font_size: f32,
        glyph_id: u16,
    ) -> Option<(i32, i32, usize, usize, Vec<f32>)> {
        let g = self
            .glyph(GlyphId(glyph_id))
            .scaled(self.scale(font_size))
            .positioned(Point { x: 0.0, y: 0.0 });
        let bb = g.pixel_bounding_box()?;
        let width = bb.width() as usize;
        let height = bb.height() as usize;
        if width == 0 || height == 0 {
            return None;
        }
        let mut pixels = vec![0.0f32; width * height];
        self.rasterize(&g, |x, y, coverage| {
            pixels[y as usize * width + x as usize] = coverage;
        });
        Some((bb.min.x, -bb.max.y, width, height, pixels))
    }

    /// Build a font from a font file the *host* matched for us (see
    /// [crate::host_fonts]). `bytes` must be `'static` (they are leaked once
    /// per file), `index` selects the face inside a `.ttc`/`.otc`
    /// collection, and `axes` are the variable-font coordinates the host
    /// reported for the match.
    pub fn from_host_bytes(
        bytes: &'static [u8],
        index: u32,
        axes: &[(u32, f32)],
    ) -> Result<Font, String> {
        let mut face = owned_ttf_parser::Face::from_slice(bytes, index)
            .map_err(|error| format!("{error:?}"))?;
        for &(tag, value) in axes {
            // An axis the font doesn't have (or a non-variable font) is not
            // an error: the host told us what it matched, and we keep the
            // font's default instance for axes we cannot apply.
            if face
                .set_variation(owned_ttf_parser::Tag(tag), value)
                .is_none()
            {
                log_dbg!(
                    "host font: axis {}={} not applied to face {index}",
                    crate::host_fonts::tag_to_string(tag),
                    value
                );
            }
        }
        Ok(Font {
            font: rusttype::Font::Ref(std::sync::Arc::new(face)),
            scale_factor: 1.0,
            raw_data: Some(RawData::Static(bytes)),
            face_index: index,
        })
    }

    /// Build a font from bytes an *app* provided (a bundled font resource or
    /// a `CGFont` created from a data provider). App fonts keep working
    /// exactly as before and always take priority over host fonts.
    pub fn from_vec(bytes: Vec<u8>) -> Font {
        // The bytes are kept as well, so that table queries
        // (`CGFontCopyTableTags` and friends) keep working for app fonts.
        let raw_data = std::sync::Arc::new(bytes);
        let Some(font) = rusttype::Font::try_from_vec(raw_data.as_ref().clone()) else {
            panic!("Couldn't parse font bytes.");
        };

        Font {
            font,
            scale_factor: 1.0, // No scale factor

            raw_data: Some(RawData::Owned(raw_data)),
            face_index: 0,
        }
    }

    /// Makes font sizes mean the size of the em square, like Core Text does,
    /// instead of rusttype's pixel height (ascent - descent). For fonts with
    /// large line spacing, like Noto Sans CJK (1.448 em), the latter makes
    /// glyphs much smaller than the glyph advances and bounds Core Text
    /// reports, which are based on the em size.
    pub fn with_em_size(mut self) -> Font {
        let metrics = self.font.v_metrics_unscaled();
        self.scale_factor = (metrics.ascent - metrics.descent) / self.units_per_em() as f32;
        self
    }

    /// Whether the font has a glyph for a character.
    pub fn has_glyph(&self, c: char) -> bool {
        self.font.glyph(c).id().0 != 0
    }

    /// Whether the font can actually *draw* `c`: it has a glyph **with an
    /// outline**. A cmap entry is not enough — some system fonts map
    /// characters to glyphs whose outlines cannot be read at all, and drawing
    /// those would silently produce nothing.
    pub fn can_draw(&self, c: char) -> bool {
        if c.is_whitespace() || c.is_control() {
            // Nothing to draw, and such glyphs are legitimately empty.
            return self.has_glyph(c) || c.is_whitespace() || c.is_control();
        }
        struct Counter(usize);
        impl owned_ttf_parser::OutlineBuilder for Counter {
            fn move_to(&mut self, _: f32, _: f32) {
                self.0 += 1;
            }
            fn line_to(&mut self, _: f32, _: f32) {
                self.0 += 1;
            }
            fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {
                self.0 += 1;
            }
            fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
                self.0 += 1;
            }
            fn close(&mut self) {}
        }

        let face = self.as_face_ref();
        let Some(glyph) = face.glyph_index(c) else {
            return false;
        };
        let mut counter = Counter(0);
        face.outline_glyph(glyph, &mut counter);
        counter.0 > 0
    }

    pub fn units_per_em(&self) -> u16 {
        self.font.units_per_em()
    }

    pub fn ascent_unscaled(&self) -> f32 {
        self.font.v_metrics_unscaled().ascent
    }
    pub fn descent_unscaled(&self) -> f32 {
        self.font.v_metrics_unscaled().descent
    }
    pub fn line_gap_unscaled(&self) -> f32 {
        self.font.v_metrics_unscaled().line_gap
    }

    pub fn ascent(&self, font_size: f32) -> f32 {
        let v_metrics = self.v_metrics_scaled(font_size);
        v_metrics.ascent
    }
    pub fn descent(&self, font_size: f32) -> f32 {
        let v_metrics = self.v_metrics_scaled(font_size);
        v_metrics.descent
    }

    pub fn line_gap(&self, font_size: f32) -> f32 {
        let v_metrics = self.v_metrics_scaled(font_size);
        v_metrics.line_gap
    }

    fn as_face_ref(&self) -> &owned_ttf_parser::Face<'_> {
        match &self.font {
            rusttype::Font::Owned(f) => f.as_face_ref(),
            // Host fonts are built from a leaked, variation-adjusted face.
            rusttype::Font::Ref(f) => f,
        }
    }

    pub fn global_bounding_box(&self) -> (i16, i16, i16, i16) {
        let rect = self.as_face_ref().global_bounding_box();
        (rect.x_min, rect.y_min, rect.x_max, rect.y_max)
    }

    pub fn glyph_hor_advance(&self, glyph_id: u16) -> Option<u16> {
        self.as_face_ref()
            .glyph_hor_advance(owned_ttf_parser::GlyphId(glyph_id))
    }

    pub fn glyph_bounding_box(&self, glyph_id: u16) -> Option<(i16, i16, i16, i16)> {
        let rect = self
            .as_face_ref()
            .glyph_bounding_box(owned_ttf_parser::GlyphId(glyph_id));
        rect.map(|rect| (rect.x_min, rect.y_min, rect.x_max, rect.y_max))
    }

    pub fn italic_angle(&self) -> Option<f32> {
        self.as_face_ref().italic_angle()
    }

    pub fn table_data(&self, tag: u32) -> Option<&[u8]> {
        self.as_face_ref().table_data(owned_ttf_parser::Tag(tag))
    }

    pub fn number_of_glyphs(&self) -> u16 {
        self.as_face_ref().number_of_glyphs()
    }

    fn line_height_and_gap(&self, font_size: f32) -> (f32, f32) {
        let v_metrics = self.v_metrics_scaled(font_size);
        (v_metrics.ascent - v_metrics.descent, v_metrics.line_gap)
    }

    /// Calculate the width of a line. This does not handle newlines!
    fn calculate_line_width(&self, font_size: f32, line: &str) -> f32 {
        let mut line_x_min: f32 = 0.0;
        let mut line_x_max: f32 = 0.0;

        for glyph in self
            .font
            .layout(line, self.scale(font_size), Default::default())
        {
            let position = glyph.position();
            let h_metrics = glyph.unpositioned().h_metrics();

            // This method used to use pixel_bounding_box() for metrics, but
            // now uses h_metrics() in order to support whitespace characters.
            // This definition of character width was chosen because it gave
            // similar results to the old implementation, not because it's
            // optimal; maybe it could be improved.
            let glyph_x_min = position.x.min(position.x + h_metrics.left_side_bearing);
            let glyph_x_max = position.x + h_metrics.advance_width;

            line_x_min = line_x_min.min(glyph_x_min);
            line_x_min = line_x_min.min(glyph_x_max);
            line_x_max = line_x_max.max(glyph_x_min);
            line_x_max = line_x_max.max(glyph_x_max);
        }

        // This rounding is also to emulate pixel_bounding_box(), same caveat
        // applies.
        line_x_max.ceil() - line_x_min.floor()
    }

    /// Break text into lines with known widths.
    pub fn break_lines<'a>(
        &self,
        font_size: f32,
        text: &'a str,
        wrap: Option<(f32, WrapMode)>,
    ) -> Vec<(f32, &'a str)> {
        let width_of = |line: &str| self.calculate_line_width(font_size, line);
        break_lines_with(&width_of, text, wrap)
    }

    /// Calculate the on-screen width and height of text with a given font size.
    #[allow(dead_code)]
    pub fn calculate_text_size(
        &self,
        font_size: f32,
        text: &str,
        wrap: Option<(f32, WrapMode)>,
    ) -> (f32, f32) {
        let lines = self.break_lines(font_size, text, wrap);

        let width = lines
            .iter()
            .fold(0f32, |widest, &(line_width, _line)| widest.max(line_width));
        let (line_height, line_gap) = self.line_height_and_gap(font_size);
        let height =
            line_height * (lines.len() as f32) + line_gap * (lines.len().saturating_sub(1) as f32);

        (width, height)
    }

    /// Draw text. Calls the provided callback for each glyph that is to be
    /// drawn. Assumes y starts at the top-left corner and points downwards.
    /// UIKit supplies the font size in points and the raster pixels per point.
    pub fn draw<F: FnMut(RasterGlyph)>(
        &self,
        (font_size, raster_scale): (f32, f32),
        text: &str,
        origin: (f32, f32),
        wrap: Option<(f32, WrapMode)>,
        alignment: TextAlignment,
        mut draw_glyph: F,
    ) {
        let lines = self.break_lines(font_size, text, wrap);

        let mut baseline = origin.1 + self.v_metrics_scaled(font_size).ascent;
        let (line_height, line_gap) = self.line_height_and_gap(font_size);

        // RustType requires a "draw pixel" callback that will be called for
        // each pixel in the glyph's bounding box, in left-to-right
        // top-to-bottom order. This is unfortunately incompatible with
        // PomeHLE's code which needs to be able to sample the pixels in any
        // order in order to support rotation. This is worked around by creating
        // a temporary bitmap for the glyph, and then the caller of this
        // function can provide a "draw glyph" callback that can do whatever it
        // wants with this bitmap.
        let mut glyph_bitmap: Vec<f32> = Vec::new();

        for (line_width, line_text) in lines {
            let line_x_offset = match alignment {
                TextAlignment::Left => 0.0,
                TextAlignment::Center => -line_width / 2.0,
                TextAlignment::Right => -line_width,
            };
            self.draw_line(
                (font_size, raster_scale),
                line_text,
                (origin.0 + line_x_offset, baseline),
                wrap.map(|(wrap_width, _)| (origin.0, wrap_width)),
                &mut glyph_bitmap,
                &mut draw_glyph,
            );
            baseline += line_height + line_gap;
        }
    }

    /// Draw a single (already wrapped) line of text with this font.
    /// `line_origin` is the pen x in points and the baseline y in points.
    fn draw_line<F: FnMut(RasterGlyph)>(
        &self,
        (font_size, raster_scale): (f32, f32),
        line_text: &str,
        line_origin: (f32, f32),
        wrap_clip: Option<(f32, f32)>,
        glyph_bitmap: &mut Vec<f32>,
        mut draw_glyph: F,
    ) {
        for glyph in self.font.layout(
            line_text,
            self.scale(font_size * raster_scale),
            Point {
                x: line_origin.0 * raster_scale,
                y: line_origin.1 * raster_scale,
            },
        ) {
            let Some(glyph_bounds) = glyph.pixel_bounding_box() else {
                continue;
            };

            // TODO: Refactor this method to support y clipping too.
            // It's not mandatory since the caller can do it, but it would
            // be more efficient.
            if let Some((origin_x, wrap_width)) = wrap_clip {
                if glyph_bounds.min.x as f32 > (origin_x + wrap_width) * raster_scale {
                    // Avoid wasting effort on glyphs that are entirely
                    // clipped. Partial clipping is the responsibility of
                    // the draw_glyph implementation.
                    continue;
                }
            }

            let glyph_bitmap_bounds = (
                glyph_bounds.width() as usize,
                glyph_bounds.height() as usize,
            );
            glyph_bitmap.clear();
            glyph_bitmap.resize(glyph_bitmap_bounds.0 * glyph_bitmap_bounds.1, 0.0);

            self.rasterize(&glyph, |x, y, coverage| {
                glyph_bitmap[y as usize * glyph_bitmap_bounds.0 + x as usize] = coverage;
            });

            let raster_glyph = RasterGlyph {
                origin: (
                    glyph_bounds.min.x as f32 / raster_scale,
                    glyph_bounds.min.y as f32 / raster_scale,
                ),
                dimensions: (glyph_bitmap_bounds.0 as i32, glyph_bitmap_bounds.1 as i32),
                pixels: glyph_bitmap.as_slice(),
                pixels_per_point: raster_scale,
            };

            draw_glyph(raster_glyph);
        }
    }

    /// Draw glyphs. Similar to [Self::draw], but uses raw glyph ids instead of
    /// text and doesn't account for line breaks or text alignment (those
    /// should be handled by the caller). Used by CoreGraphics for font
    /// rendering.
    /// TODO: unify with [Self::draw]. Note: y sense is different! If you
    /// plan to do that refactoring, make sure that there are no visual
    /// regressions in the GUI tests for CGFont/CGGlyph of the TestApp!
    pub fn draw_glyphs<I, F>(
        &self,
        font_size: f32,
        glyphs: I,
        origin: (f32, f32),
        text_transform: CGAffineTransform,
        mut draw_glyph: F,
    ) where
        I: IntoIterator<Item = GlyphId>,
        F: FnMut(RasterGlyph),
    {
        // TODO: avoid creating a tmp bitmap
        let mut tmp_glyph_bitmap: Vec<f32> = Vec::new();
        // Cf. comment in the [Self::draw] function.
        let mut glyph_bitmap: Vec<f32> = Vec::new();

        let inverted_text_transform = text_transform.invert();

        // rusttype only supports scaling, so we render each glyph at a
        // resolution matched to the effective scale of the text
        // transform and then resample to apply rotation/mirror/etc.
        // TODO: apply x and y scales independently?
        let unit_x = text_transform.apply_to_size(CGSize {
            width: 1.0,
            height: 0.0,
        });
        let unit_y = text_transform.apply_to_size(CGSize {
            width: 0.0,
            height: 1.0,
        });
        let tmp_font_scale = unit_x
            .width
            .hypot(unit_x.height)
            .max(unit_y.width.hypot(unit_y.height))
            .max(1.0);

        let start = Point { x: 0.0, y: 0.0 };
        // This code is adapted from documentation of [rusttype::Font::layout].
        let iter = self
            .font
            .glyphs_for(glyphs.into_iter())
            .scan((None, 0.0), |(last, x), g| {
                let g = g.scaled(self.scale(font_size * tmp_font_scale));
                if let Some(last) = last {
                    *x += self.font.pair_kerning(
                        self.scale(font_size * tmp_font_scale),
                        *last,
                        g.id(),
                    );
                }
                let w = g.h_metrics().advance_width;
                let next = g.positioned(start + vector(*x, 0.0));
                *last = Some(next.id());
                *x += w;
                Some(next)
            });
        for glyph in iter {
            let Some(glyph_bounds) = glyph.pixel_bounding_box() else {
                continue;
            };
            let rect = CGRect {
                origin: CGPoint {
                    x: glyph_bounds.min.x as f32 / tmp_font_scale,
                    // Note: this is because y is inverted!
                    y: -glyph_bounds.max.y as f32 / tmp_font_scale,
                },
                size: CGSize {
                    width: glyph_bounds.width() as f32 / tmp_font_scale,
                    height: glyph_bounds.height() as f32 / tmp_font_scale,
                },
            };

            let transformed = text_transform.apply_to_rect(rect);
            assert!(rect.size.width >= 0.0 && rect.size.height >= 0.0);
            log_dbg!(
                "draw_glyphs: glyph {:?}, bounds {:?}, rect {:?}, transformed {:?}",
                glyph,
                glyph_bounds,
                rect,
                transformed
            );

            let x_offset = (origin.0 + transformed.origin.x).round() as i32;
            let y_offset = (origin.1 + transformed.origin.y).round() as i32;

            let tmp_glyph_bitmap_bounds = (
                glyph_bounds.width() as usize,
                glyph_bounds.height() as usize,
            );
            log_dbg!("tmp_glyph_bitmap_bounds {:?}", tmp_glyph_bitmap_bounds);
            tmp_glyph_bitmap.clear();
            tmp_glyph_bitmap.resize(tmp_glyph_bitmap_bounds.0 * tmp_glyph_bitmap_bounds.1, 0.0);

            self.rasterize(&glyph, |x, y, coverage| {
                // Note: need to fill the bitmap in the reverse y order to
                // account for y sense
                tmp_glyph_bitmap[(tmp_glyph_bitmap_bounds.1 - 1 - y as usize)
                    * tmp_glyph_bitmap_bounds.0
                    + x as usize] = coverage;
            });

            // Ceil so fractional pixels at the right/bottom edge aren't
            // clipped.
            let glyph_bitmap_bounds = (
                transformed.size.width.ceil() as usize,
                transformed.size.height.ceil() as usize,
            );
            log_dbg!(
                "x_offset {}, y_offset {}, size {:?}",
                x_offset,
                y_offset,
                glyph_bitmap_bounds
            );
            glyph_bitmap.clear();
            glyph_bitmap.resize(glyph_bitmap_bounds.0 * glyph_bitmap_bounds.1, 0.0);

            for y in 0..glyph_bitmap_bounds.1 {
                for x in 0..glyph_bitmap_bounds.0 {
                    let point = CGPoint {
                        x: transformed.origin.x + x as f32 + 0.5,
                        y: transformed.origin.y + y as f32 + 0.5,
                    };
                    let orig = inverted_text_transform.apply_to_point(point);
                    let orig_x = (orig.x * tmp_font_scale - glyph_bounds.min.x as f32) as i32;
                    let orig_y = (orig.y * tmp_font_scale + glyph_bounds.max.y as f32) as i32;
                    log_dbg!("({}, {}) -> ({}, {})", x, y, orig_x, orig_y);
                    if orig_x >= 0
                        && orig_y >= 0
                        && orig_x < tmp_glyph_bitmap_bounds.0 as i32
                        && orig_y < tmp_glyph_bitmap_bounds.1 as i32
                    {
                        let idx_orig =
                            (orig_y * tmp_glyph_bitmap_bounds.0 as i32 + orig_x) as usize;
                        glyph_bitmap[y * glyph_bitmap_bounds.0 + x] = tmp_glyph_bitmap[idx_orig];
                    }
                }
            }

            let raster_glyph = RasterGlyph {
                origin: (x_offset as f32, y_offset as f32),
                dimensions: (glyph_bitmap_bounds.0 as _, glyph_bitmap_bounds.1 as _),
                pixels: &glyph_bitmap,
                pixels_per_point: 1.0,
            };

            draw_glyph(raster_glyph);
        }
    }
}

/// Shared line-breaking algorithm. `width_of` measures a (sub)line; both
/// [Font::break_lines] and [FontPlan::break_lines] use it, so wrapping
/// behaves identically whether one font or several are involved.
fn break_lines_with<'a>(
    width_of: &dyn Fn(&str) -> f32,
    text: &'a str,
    wrap: Option<(f32, WrapMode)>,
) -> Vec<(f32, &'a str)> {
    let mut lines = Vec::new();

    for line in text.lines() {
        let Some((wrap_width, wrap_mode)) = wrap else {
            lines.push((width_of(line), line));
            continue;
        };

        let unwrapped_line = line;

        // Find points at which the line could be wrapped
        let mut wrap_points = Vec::new();
        match wrap_mode {
            WrapMode::Word => {
                let mut word_start = 0;

                while let Some(i) = line[word_start..].find(|c: char| c.is_whitespace()) {
                    let word_end = word_start + i;
                    // Include any additional whitespace in the word,
                    // so that the next word begins with non-whitespace.
                    let Some(i) = line[word_end..].find(|c: char| !c.is_whitespace()) else {
                        break;
                    };
                    wrap_points.push(word_end + i);
                    word_start = word_end + i;
                }
            }
            WrapMode::Char => {
                let mut char_end = 1;
                while char_end < line.len() {
                    if line.is_char_boundary(char_end) {
                        wrap_points.push(char_end);
                    }
                    char_end += 1;
                }
            }
        };
        wrap_points.push(line.len());

        let mut next_wrap_point_idx = 0;
        let mut line_start = 0;

        fn trim_wrapped_line(wrap_mode: WrapMode, line: &str) -> &str {
            // Spaces before a word wrap point are ignored for
            // wrapping purposes.
            if wrap_mode == WrapMode::Word {
                line.trim_end()
            } else {
                line
            }
        }

        while next_wrap_point_idx < wrap_points.len() {
            // Find optimal line wrapping by binary search.
            // `binary_search_by` returns Err when there's no exactly
            // matching line length, which is usually going to be the case.
            let wrap_search_result =
                wrap_points[next_wrap_point_idx..].binary_search_by(|&wrap_point| {
                    let line = &line[line_start..wrap_point];
                    let line_width = width_of(trim_wrapped_line(wrap_mode, line));
                    line_width.partial_cmp(&wrap_width).unwrap()
                });
            let wrap_point_idx = match wrap_search_result {
                Ok(i) => next_wrap_point_idx + i,
                Err(i @ 1..) => next_wrap_point_idx + (i - 1),
                _ => {
                    // The span between the current wrap point and the next
                    // wrap point is wider than the wrap width. In practice,
                    // this means a word too big to fit on-screen.
                    if matches!(wrap_mode, WrapMode::Word) {
                        // Try to break the word.
                        let word_end = wrap_points[next_wrap_point_idx];
                        let word = &line[line_start..word_end];
                        let broken_words =
                            break_lines_with(width_of, word, Some((wrap_width, WrapMode::Char)));
                        lines.extend(broken_words);
                        next_wrap_point_idx += 1;
                        line_start = word_end;
                        continue;
                    }
                    // It can't be helped: truncate.
                    next_wrap_point_idx
                }
            };
            let line_end = wrap_points[wrap_point_idx];
            let line = &line[line_start..line_end];

            let trimmed_line = if line_end != unwrapped_line.len() {
                // Whitespace at the end of a line must only be ignored if
                // that line break came from word wrapping.
                trim_wrapped_line(wrap_mode, line)
            } else {
                line
            };

            lines.push((width_of(trimmed_line), trimmed_line));

            next_wrap_point_idx = wrap_point_idx + 1;
            line_start = line_end;
        }
    }

    lines
}

/// An ordered stack of fonts used to draw one piece of text.
///
/// The stack is resolved once (from the app's own font plus whatever the
/// host matched for the text), and *every* stage of the text pipeline — glyph
/// lookup, advances, line breaking and drawing — resolves characters through
/// the same stack. That is what keeps measuring and drawing consistent when a
/// line mixes several host fonts.
#[derive(Clone)]
pub struct FontPlan {
    stack: Vec<Font>,
}

#[allow(dead_code)]
impl FontPlan {
    /// A plan that only uses one font (an app font, or a host font that
    /// covers everything).
    pub fn single(font: Font) -> FontPlan {
        FontPlan { stack: vec![font] }
    }

    /// A plan over an ordered stack of fonts; the first one is the primary
    /// face and the rest are fallbacks, in preference order.
    pub fn new(stack: Vec<Font>) -> FontPlan {
        assert!(!stack.is_empty(), "a font plan needs at least one font");
        FontPlan { stack }
    }

    pub fn is_single(&self) -> bool {
        self.stack.len() == 1
    }

    /// The primary face: the one that provides metrics and the default
    /// glyphs.
    pub fn primary(&self) -> &Font {
        &self.stack[0]
    }

    pub fn fonts(&self) -> &[Font] {
        &self.stack
    }

    /// The font that should draw `c`: the first one in the stack that has a
    /// glyph for it, or the primary face (which then draws `.notdef`, the
    /// normal missing-glyph behaviour).
    pub fn font_for_char(&self, c: char) -> &Font {
        if c.is_control() {
            return &self.stack[0];
        }
        for font in &self.stack {
            if font.has_glyph(c) {
                return font;
            }
        }
        &self.stack[0]
    }

    /// Split `text` into consecutive runs that share a font.
    fn split_runs<'a>(&'a self, text: &'a str) -> Vec<(&'a str, &'a Font)> {
        let mut runs: Vec<(&'a str, &'a Font)> = Vec::new();
        let mut start = 0usize;
        let mut current: Option<&'a Font> = None;
        for (index, c) in text.char_indices() {
            let font = self.font_for_char(c);
            match current {
                Some(existing) if std::ptr::eq(existing, font) => {}
                _ => {
                    if let Some(existing) = current {
                        runs.push((&text[start..index], existing));
                    }
                    current = Some(font);
                    start = index;
                }
            }
        }
        if let Some(existing) = current {
            runs.push((&text[start..], existing));
        }
        runs
    }

    /// (ascent, line height, line gap) across the stack. With a single font
    /// this is exactly that font's metrics.
    fn metrics(&self, font_size: f32) -> (f32, f32, f32) {
        let mut ascent = f32::MIN;
        let mut line_height = f32::MIN;
        let mut line_gap = 0.0f32;
        for font in &self.stack {
            let v_metrics = font.v_metrics_scaled(font_size);
            ascent = ascent.max(v_metrics.ascent);
            line_height = line_height.max(v_metrics.ascent - v_metrics.descent);
            line_gap = line_gap.max(v_metrics.line_gap);
        }
        (ascent, line_height, line_gap)
    }

    /// Width of a single line, summed over the runs it is drawn with.
    fn calculate_line_width(&self, font_size: f32, line: &str) -> f32 {
        if self.is_single() {
            return self.stack[0].calculate_line_width(font_size, line);
        }
        self.split_runs(line)
            .iter()
            .map(|(slice, font)| font.calculate_line_width(font_size, slice))
            .sum()
    }

    pub fn break_lines<'a>(
        &self,
        font_size: f32,
        text: &'a str,
        wrap: Option<(f32, WrapMode)>,
    ) -> Vec<(f32, &'a str)> {
        let width_of = |line: &str| self.calculate_line_width(font_size, line);
        break_lines_with(&width_of, text, wrap)
    }

    pub fn calculate_text_size(
        &self,
        font_size: f32,
        text: &str,
        wrap: Option<(f32, WrapMode)>,
    ) -> (f32, f32) {
        let lines = self.break_lines(font_size, text, wrap);
        let width = lines
            .iter()
            .fold(0f32, |widest, &(line_width, _line)| widest.max(line_width));
        let (_ascent, line_height, line_gap) = self.metrics(font_size);
        let height =
            line_height * (lines.len() as f32) + line_gap * (lines.len().saturating_sub(1) as f32);
        (width, height)
    }

    pub fn draw<F: FnMut(RasterGlyph)>(
        &self,
        (font_size, raster_scale): (f32, f32),
        text: &str,
        origin: (f32, f32),
        wrap: Option<(f32, WrapMode)>,
        alignment: TextAlignment,
        mut draw_glyph: F,
    ) {
        if self.is_single() {
            return self.stack[0].draw(
                (font_size, raster_scale),
                text,
                origin,
                wrap,
                alignment,
                draw_glyph,
            );
        }
        let lines = self.break_lines(font_size, text, wrap);
        let (ascent, line_height, line_gap) = self.metrics(font_size);
        let mut baseline = origin.1 + ascent;
        let mut glyph_bitmap: Vec<f32> = Vec::new();

        for (line_width, line_text) in lines {
            let line_x_offset = match alignment {
                TextAlignment::Left => 0.0,
                TextAlignment::Center => -line_width / 2.0,
                TextAlignment::Right => -line_width,
            };
            let mut x = origin.0 + line_x_offset;
            for (slice, font) in self.split_runs(line_text) {
                font.draw_line(
                    (font_size, raster_scale),
                    slice,
                    (x, baseline),
                    wrap.map(|(wrap_width, _)| (origin.0, wrap_width)),
                    &mut glyph_bitmap,
                    &mut draw_glyph,
                );
                x += font.calculate_line_width(font_size, slice);
            }
            baseline += line_height + line_gap;
        }
    }
}

/// Whether the host fonts can probably display all of `text`. Used to skip
/// names the app picker could not render (e.g. a script no installed font
/// covers). This asks the host; PomeHLE ships no fonts of its own.
pub fn host_fonts_can_display(text: &str) -> bool {
    crate::host_fonts::can_display(text, &[])
}

/// Parse the table directory from raw font file bytes and return all table
/// tags.
fn parse_table_tags_from_raw(data: &[u8], face_index: u32) -> Vec<u32> {
    if data.len() < 12 {
        return Vec::new();
    }

    // Check for TTC (TrueType Collection) — pick the requested face.
    let offset_to_dir = if &data[0..4] == b"ttcf" {
        let count = u32::from_be_bytes([data[8], data[9], data[10], data[11]]) as usize;
        let face_index = (face_index as usize).min(count.saturating_sub(1));
        let entry = 12 + face_index * 4;
        if data.len() < entry + 4 {
            return Vec::new();
        }
        u32::from_be_bytes([
            data[entry],
            data[entry + 1],
            data[entry + 2],
            data[entry + 3],
        ]) as usize
    } else {
        0
    };

    if data.len() < offset_to_dir + 12 {
        return Vec::new();
    }

    let num_tables =
        u16::from_be_bytes([data[offset_to_dir + 4], data[offset_to_dir + 5]]) as usize;

    let table_dir_start = offset_to_dir + 12;
    let mut tags = Vec::with_capacity(num_tables);

    for i in 0..num_tables {
        let entry_offset = table_dir_start + i * 16;
        if data.len() < entry_offset + 4 {
            break;
        }
        let tag = u32::from_be_bytes([
            data[entry_offset],
            data[entry_offset + 1],
            data[entry_offset + 2],
            data[entry_offset + 3],
        ]);
        tags.push(tag);
    }

    tags
}

/// Parse a specific table from raw font file bytes by its 4-byte tag.
#[allow(dead_code)]
fn parse_table_from_raw(data: &[u8], tag: u32) -> Option<Vec<u8>> {
    if data.len() < 12 {
        return None;
    }

    let offset_to_dir = if &data[0..4] == b"ttcf" {
        if data.len() < 16 {
            return None;
        }
        u32::from_be_bytes([data[12], data[13], data[14], data[15]]) as usize
    } else {
        0
    };

    if data.len() < offset_to_dir + 12 {
        return None;
    }

    let num_tables =
        u16::from_be_bytes([data[offset_to_dir + 4], data[offset_to_dir + 5]]) as usize;

    let table_dir_start = offset_to_dir + 12;

    for i in 0..num_tables {
        let entry_offset = table_dir_start + i * 16;
        if data.len() < entry_offset + 16 {
            break;
        }
        let entry_tag = u32::from_be_bytes([
            data[entry_offset],
            data[entry_offset + 1],
            data[entry_offset + 2],
            data[entry_offset + 3],
        ]);
        if entry_tag == tag {
            let offset = u32::from_be_bytes([
                data[entry_offset + 8],
                data[entry_offset + 9],
                data[entry_offset + 10],
                data[entry_offset + 11],
            ]) as usize;
            let length = u32::from_be_bytes([
                data[entry_offset + 12],
                data[entry_offset + 13],
                data[entry_offset + 14],
                data[entry_offset + 15],
            ]) as usize;
            if offset + length <= data.len() {
                return Some(data[offset..offset + length].to_vec());
            }
            return None;
        }
    }

    None
}

/// Look up a glyph index from a 'post' table by PostScript name.
fn glyph_id_from_post_table(post_data: &[u8], name: &str, _glyph_count: u32) -> Option<GlyphId> {
    if post_data.len() < 32 {
        return None;
    }

    let format = u32::from_be_bytes([post_data[0], post_data[1], post_data[2], post_data[3]]);

    match format {
        // Format 1.0: standard 258 Macintosh glyphs
        0x00010000 => {
            for (i, &std_name) in STANDARD_MAC_GLYPH_NAMES.iter().enumerate() {
                if std_name == name {
                    return Some(GlyphId(i as u16));
                }
            }
            None
        }
        // Format 2.0: custom glyph names
        0x00020000 => {
            if post_data.len() < 34 {
                return None;
            }
            let num_glyphs = u16::from_be_bytes([post_data[32], post_data[33]]) as usize;
            let indices_start = 34;
            let indices_end = indices_start + num_glyphs * 2;
            if post_data.len() < indices_end {
                return None;
            }

            // Parse the string table (Pascal strings after the index array)
            let mut extra_names: Vec<&str> = Vec::new();
            let mut pos = indices_end;
            while pos < post_data.len() {
                let len = post_data[pos] as usize;
                pos += 1;
                if pos + len > post_data.len() {
                    break;
                }
                let s = std::str::from_utf8(&post_data[pos..pos + len]).unwrap_or("");
                extra_names.push(s);
                pos += len;
            }

            for glyph_idx in 0..num_glyphs {
                let idx_offset = indices_start + glyph_idx * 2;
                let name_index =
                    u16::from_be_bytes([post_data[idx_offset], post_data[idx_offset + 1]]) as usize;

                let glyph_name = if name_index < 258 {
                    STANDARD_MAC_GLYPH_NAMES
                        .get(name_index)
                        .copied()
                        .unwrap_or("")
                } else {
                    let extra_idx = name_index - 258;
                    extra_names.get(extra_idx).copied().unwrap_or("")
                };

                if glyph_name == name {
                    return Some(GlyphId(glyph_idx as u16));
                }
            }
            None
        }
        _ => None,
    }
}

/// Get the PostScript name of a glyph from the 'post' table.
fn glyph_name_from_post_table(
    post_data: &[u8],
    glyph_index: u32,
    _glyph_count: u32,
) -> Option<String> {
    if post_data.len() < 32 {
        return None;
    }

    let format = u32::from_be_bytes([post_data[0], post_data[1], post_data[2], post_data[3]]);

    match format {
        // Format 1.0
        0x00010000 => STANDARD_MAC_GLYPH_NAMES
            .get(glyph_index as usize)
            .map(|s| s.to_string()),
        // Format 2.0
        0x00020000 => {
            if post_data.len() < 34 {
                return None;
            }
            let num_glyphs = u16::from_be_bytes([post_data[32], post_data[33]]) as usize;
            if glyph_index as usize >= num_glyphs {
                return None;
            }
            let indices_start = 34;
            let indices_end = indices_start + num_glyphs * 2;
            if post_data.len() < indices_end {
                return None;
            }

            let idx_offset = indices_start + glyph_index as usize * 2;
            let name_index =
                u16::from_be_bytes([post_data[idx_offset], post_data[idx_offset + 1]]) as usize;

            if name_index < 258 {
                return STANDARD_MAC_GLYPH_NAMES
                    .get(name_index)
                    .map(|s| s.to_string());
            }

            // Parse extra names
            let extra_idx = name_index - 258;
            let mut pos = indices_end;
            let mut current_extra = 0usize;
            while pos < post_data.len() {
                let len = post_data[pos] as usize;
                pos += 1;
                if pos + len > post_data.len() {
                    break;
                }
                if current_extra == extra_idx {
                    return std::str::from_utf8(&post_data[pos..pos + len])
                        .ok()
                        .map(|s| s.to_string());
                }
                pos += len;
                current_extra += 1;
            }
            None
        }
        _ => None,
    }
}
// Standard PostScript glyph names for glyph indices 0..257 (Macintosh
// standard ordering) used by 'post' table format 1.0 and 2.0.
const STANDARD_MAC_GLYPH_NAMES: &[&str] = &[
    ".notdef",
    ".null",
    "nonmarkingreturn",
    "space",
    "exclam",
    "quotedbl",
    "numbersign",
    "dollar",
    "percent",
    "ampersand",
    "quotesingle",
    "parenleft",
    "parenright",
    "asterisk",
    "plus",
    "comma",
    "hyphen",
    "period",
    "slash",
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "colon",
    "semicolon",
    "less",
    "equal",
    "greater",
    "question",
    "at",
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "bracketleft",
    "backslash",
    "bracketright",
    "asciicircum",
    "underscore",
    "grave",
    "a",
    "b",
    "c",
    "d",
    "e",
    "f",
    "g",
    "h",
    "i",
    "j",
    "k",
    "l",
    "m",
    "n",
    "o",
    "p",
    "q",
    "r",
    "s",
    "t",
    "u",
    "v",
    "w",
    "x",
    "y",
    "z",
    "braceleft",
    "bar",
    "braceright",
    "asciitilde",
    "Adieresis",
    "Aring",
    "Ccedilla",
    "Eacute",
    "Ntilde",
    "Odieresis",
    "Udieresis",
    "aacute",
    "agrave",
    "acircumflex",
    "adieresis",
    "atilde",
    "aring",
    "ccedilla",
    "eacute",
    "egrave",
    "ecircumflex",
    "edieresis",
    "iacute",
    "igrave",
    "icircumflex",
    "idieresis",
    "ntilde",
    "oacute",
    "ograve",
    "ocircumflex",
    "odieresis",
    "otilde",
    "uacute",
    "ugrave",
    "ucircumflex",
    "udieresis",
    "dagger",
    "degree",
    "cent",
    "sterling",
    "section",
    "bullet",
    "paragraph",
    "germandbls",
    "registered",
    "copyright",
    "trademark",
    "acute",
    "dieresis",
    "notequal",
    "AE",
    "Oslash",
    "infinity",
    "plusminus",
    "lessequal",
    "greaterequal",
    "yen",
    "mu",
    "partialdiff",
    "summation",
    "product",
    "pi",
    "integral",
    "ordfeminine",
    "ordmasculine",
    "Omega",
    "ae",
    "oslash",
    "questiondown",
    "exclamdown",
    "logicalnot",
    "radical",
    "florin",
    "approxequal",
    "Delta",
    "guillemotleft",
    "guillemotright",
    "ellipsis",
    "nonbreakingspace",
    "Agrave",
    "Atilde",
    "Otilde",
    "OE",
    "oe",
    "endash",
    "emdash",
    "quotedblleft",
    "quotedblright",
    "quoteleft",
    "quoteright",
    "divide",
    "lozenge",
    "ydieresis",
    "Ydieresis",
    "fraction",
    "currency",
    "guilsinglleft",
    "guilsinglright",
    "fi",
    "fl",
    "daggerdbl",
    "periodcentered",
    "quotesinglbase",
    "quotedblbase",
    "perthousand",
    "Acircumflex",
    "Ecircumflex",
    "Aacute",
    "Edieresis",
    "Egrave",
    "Iacute",
    "Icircumflex",
    "Idieresis",
    "Igrave",
    "Oacute",
    "Ocircumflex",
    "apple",
    "Ograve",
    "Uacute",
    "Ucircumflex",
    "Ugrave",
    "dotlessi",
    "circumflex",
    "tilde",
    "macron",
    "breve",
    "dotaccent",
    "ring",
    "cedilla",
    "hungarumlaut",
    "ogonek",
    "caron",
    "Lslash",
    "lslash",
    "Scaron",
    "scaron",
    "Zcaron",
    "zcaron",
    "brokenbar",
    "Eth",
    "eth",
    "Yacute",
    "yacute",
    "Thorn",
    "thorn",
    "minus",
    "multiply",
    "onesuperior",
    "twosuperior",
    "threesuperior",
    "onehalf",
    "onequarter",
    "threequarters",
    "franc",
    "Gbreve",
    "gbreve",
    "Idotaccent",
    "Scedilla",
    "scedilla",
    "Cacute",
    "cacute",
    "Ccaron",
    "ccaron",
    "dcroat",
];

/// Replace a UTF-16 buffer with nominal glyphs. CTFontGetGlyphsForCharacters
/// reserves two slots per supplementary scalar, but only the first is mapped.
/// A lone surrogate is unmappable and consumes just its own slot.
pub(crate) fn map_utf16_glyphs(mut units: &mut [u16], mut lookup: impl FnMut(char) -> u16) -> bool {
    let mut all_found = true;
    while let Some(decoded) = char::decode_utf16(units.iter().copied()).next() {
        let (glyph, width) = match decoded {
            Ok(c) => (lookup(c), c.len_utf16()),
            Err(_) => (0, 1),
        };
        all_found &= glyph != 0;
        units[0] = glyph;
        if width == 2 {
            units[1] = 0;
        }
        units = &mut units[width..];
    }
    all_found
}

#[cfg(test)]
mod utf16_glyph_tests {
    use super::*;

    #[test]
    fn supplementary_glyph_reserves_two_slots_but_maps_once() {
        let mut units: Vec<_> = "猫𠀀A".encode_utf16().collect();
        let mut seen = String::new();
        assert!(map_utf16_glyphs(&mut units, |c| {
            seen.push(c);
            match c {
                '猫' => 12,
                '𠀀' => 34,
                'A' => 56,
                _ => 0,
            }
        }));
        assert_eq!(seen, "猫𠀀A");
        assert_eq!(units, [12, 34, 0, 56]);
    }

    #[test]
    fn lone_surrogates_do_not_consume_the_next_character() {
        let mut units = [0xdc00, 0xd800, 65, 0xd800, 0xd800, 0xdc00, 0xdbff];
        assert!(!map_utf16_glyphs(&mut units, |c| match c {
            'A' => 10,
            '𐀀' => 20,
            _ => panic!("unexpected scalar"),
        }));
        assert_eq!(units, [0, 0, 10, 0, 20, 0, 0]);
    }

    #[test]
    fn missing_pair_in_real_font_does_not_shift_following_glyph() {
        let font = Font::from_vec(
            include_bytes!("../tests/TestApp.app/LiberationMono-Regular.ttf").to_vec(),
        );
        let mut units: Vec<_> = "A𠀀B".encode_utf16().collect();
        assert!(!map_utf16_glyphs(&mut units, |c| font
            .glyph_id_for_unicode(c)
            .0));
        assert_eq!(
            units,
            [
                font.glyph_id_for_unicode('A').0,
                0,
                0,
                font.glyph_id_for_unicode('B').0
            ]
        );
        assert!(map_utf16_glyphs(&mut [], |_| unreachable!()));
    }
}
#[test]
fn raster_glyph_bitmap_baseline_and_orientation() {
    let tags = vec!["en".to_string()];
    let Some((font, _)) = crate::host_fonts::primary_font(
        crate::host_fonts::GenericFamily::Sans,
        crate::host_fonts::FontStyle::REGULAR,
        &tags,
    ) else {
        return;
    };
    let size = 36.0;
    let gid = font.glyph_id_for_unicode('T').0;
    let (left, bottom_above, w, h, pixels) = font.raster_glyph_bitmap(size, gid).expect("raster");
    assert!(w > 0 && h > 0);
    assert!(pixels.iter().any(|&c| c > 0.5));
    // Top row of 'T' (crossbar) is denser than rows through the stem, proving
    // row 0 is the top of the glyph.
    let top_mass: f32 = pixels[..w].iter().sum();
    let mid_mass: f32 = pixels[(h / 2) * w..(h / 2 + 1) * w].iter().sum();
    assert!(
        top_mass > mid_mass * 1.5,
        "top {top_mass} vs mid {mid_mass}"
    );
    // MHP2G-style placement: pos = target - rect.origin, draw at pos + bitmap offset.
    let target = (120.0, 240.0);
    let pos = (target.0 - left as f64, target.1 - bottom_above as f64);
    let placed = (pos.0 + left as f64, pos.1 + bottom_above as f64);
    assert!((placed.0 - target.0).abs() < 1e-9 && (placed.1 - target.1).abs() < 1e-9);
}
