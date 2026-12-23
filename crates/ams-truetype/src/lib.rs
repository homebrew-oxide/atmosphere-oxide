// SPDX-License-Identifier: MIT
// Copyright (c) 2017 Sean Barrett

//! Glyphs of a TrueType font: their metrics, the kerning between them, and their pixels. Text looks
//! the same as with stb_truetype. The exception are glyphs that are put together from scaled parts,
//! because stb_truetype scales these parts twice.
//!
//! Glyphs are numbers. Glyph 0 stands for characters that the font does not have.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod kerning;
mod raster;
#[cfg(feature = "test-font")]
mod test_font;

use alloc::vec::Vec;

use libm::{ceilf, floorf};
use ttf_parser::{Face, GlyphId, Rect};

pub use ttf_parser::FaceParsingError;

use crate::kerning::Kerning;
use crate::raster::Outline;
#[cfg(feature = "test-font")]
pub use crate::test_font::test_font;

/// A font in memory. Lengths are in units of the font.
#[derive(Clone, Debug)]
pub struct Font<'a> {
    face: Face<'a>,
    kerning: Kerning<'a>,
}

/// The pixels that a glyph covers, relative to its origin on the baseline. `top` is negative above
/// it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PixelBox {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl<'a> Font<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, FaceParsingError> {
        let face = Face::parse(data, 0)?;
        Ok(Self {
            kerning: Kerning::new(&face),
            face,
        })
    }

    pub fn ascent(&self) -> i16 {
        self.face.tables().hhea.ascender
    }

    /// Negative below the baseline.
    pub fn descent(&self) -> i16 {
        self.face.tables().hhea.descender
    }

    pub fn line_gap(&self) -> i16 {
        self.face.tables().hhea.line_gap
    }

    pub fn units_per_em(&self) -> u16 {
        self.face.units_per_em()
    }

    /// The factor from units of the font to pixels, if the em square has a height of `pixels`.
    pub fn scale_for_em(&self, pixels: f32) -> f32 {
        pixels / f32::from(self.units_per_em())
    }

    /// The factor from units of the font to pixels, if it is `pixels` from the descent to the
    /// ascent.
    pub fn scale_for_height(&self, pixels: f32) -> f32 {
        pixels / (f32::from(self.ascent()) - f32::from(self.descent()))
    }

    /// The glyph for a character, or 0 if there is none.
    pub fn glyph_index(&self, character: char) -> u16 {
        self.face.glyph_index(character).map_or(0, |glyph| glyph.0)
    }

    /// From the origin of a glyph to the origin of the next one.
    pub fn advance(&self, glyph: u16) -> u16 {
        self.face.glyph_hor_advance(GlyphId(glyph)).unwrap_or(0)
    }

    /// What is added to the advance of `left` if `right` comes next.
    pub fn kerning(&self, left: u16, right: u16) -> i16 {
        self.kerning.advance(left, right)
    }

    fn bounds(&self, glyph: u16) -> Option<Rect> {
        match self.face.tables().glyf {
            Some(outlines) => outlines.bbox(GlyphId(glyph)),
            None => self.face.glyph_bounding_box(GlyphId(glyph)),
        }
    }

    /// The size of the bitmap of a glyph. Empty for a glyph without an outline, such as a space.
    pub fn pixel_box(&self, glyph: u16, scale: f32) -> PixelBox {
        let Some(bounds) = self.bounds(glyph) else {
            return PixelBox::default();
        };
        let [left, right] = [bounds.x_min, bounds.x_max].map(|x| f32::from(x) * scale);
        let [top, bottom] = [bounds.y_max, bounds.y_min].map(|y| -f32::from(y) * scale);
        let (left, top) = (floorf(left) as i32, floorf(top) as i32);
        PixelBox {
            left,
            top,
            width: ceilf(right) as i32 - left,
            height: ceilf(bottom) as i32 - top,
        }
    }

    /// How much of each pixel in the [`pixel_box`](Self::pixel_box) the glyph covers, row after
    /// row.
    pub fn coverage(&self, glyph: u16, scale: f32, area: PixelBox) -> Vec<u8> {
        let mut outline = Outline::new(scale, area);
        self.face.outline_glyph(GlyphId(glyph), &mut outline);
        outline.into_pixels()
    }
}
