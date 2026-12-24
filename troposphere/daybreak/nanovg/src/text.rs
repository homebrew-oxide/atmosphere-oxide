// SPDX-License-Identifier: Zlib
// Copyright (c) 2009-2013 Mikko Mononen memon@inside.org

//! Places glyphs, and keeps the ones that were drawn in a texture.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use ams_truetype::{Font, PixelBox};
use libm::floorf;

use crate::atlas::Atlas;

/// Free pixels around each glyph: one against leaking, and one for interpolation.
const PADDING: i32 = 2;

/// Which part of the text is at the position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalAlign {
    Top,
    Middle,
}

/// The size of a font in tenths of a pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FontSize(i16);

impl FontSize {
    pub fn new(pixels: f32) -> Self {
        Self((pixels * 10.0) as i16)
    }

    pub fn pixels(self) -> f32 {
        f32::from(self.0) / 10.0
    }
}

#[derive(Clone, Copy, Debug)]
struct Glyph {
    index: u16,
    /// In tenths of a pixel.
    advance: i16,
    area: PixelBox,
    /// Where the glyph with its padding is in the texture.
    texture: Option<[i32; 2]>,
}

/// A glyph on the screen and in the texture, as left, top, right and bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Quad {
    pub position: [f32; 4],
    pub texture: [f32; 4],
}

/// Whether the pixels of a glyph have to be in the texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pixels {
    Needed,
    Unneeded,
}

/// The texture has no room for another glyph.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TextureFull;

/// The glyphs of a font, and the texture they are in.
#[derive(Debug)]
pub(crate) struct Glyphs<'f> {
    font: Font<'f>,
    /// Relative to the height of a line.
    ascender: f32,
    /// Relative to the height of a line, below zero.
    descender: f32,
    glyphs: BTreeMap<(char, FontSize), Glyph>,
    atlas: Atlas,
    pixels: Vec<u8>,
    /// The rows that changed.
    dirty: Range<i32>,
}

impl<'f> Glyphs<'f> {
    pub fn new(font: Font<'f>, width: u32, height: u32) -> Self {
        // The gap between lines belongs to the ascender.
        let ascent = i32::from(font.ascent()) + i32::from(font.line_gap());
        let descent = i32::from(font.descent());
        let line = (ascent - descent) as f32;
        let mut glyphs = Self {
            font,
            ascender: ascent as f32 / line,
            descender: descent as f32 / line,
            glyphs: BTreeMap::new(),
            atlas: Atlas::new(0, 0),
            pixels: Vec::new(),
            dirty: 0..0,
        };
        glyphs.reset(width, height);
        glyphs
    }

    /// Starts with an empty texture.
    pub fn reset(&mut self, width: u32, height: u32) {
        self.glyphs.clear();
        self.atlas = Atlas::new(width as i32, height as i32);
        self.pixels = vec![0; width as usize * height as usize];
        self.dirty = 0..0;
        // The original has a white area here for its debug drawing, which moves the glyphs.
        if let Some(place) = self.atlas.add(2, 2) {
            self.write(place, 2, &[0xFF; 4]);
        }
    }

    /// Returns the rows that changed since the last call, and their pixels.
    pub fn take_changes(&mut self) -> Option<(Range<u32>, &[u8])> {
        let rows = core::mem::take(&mut self.dirty);
        if rows.is_empty() {
            return None;
        }
        let width = self.atlas.width as usize;
        let pixels = &self.pixels[rows.start as usize * width..rows.end as usize * width];
        Some((rows.start as u32..rows.end as u32, pixels))
    }

    fn write(&mut self, [x, y]: [i32; 2], width: usize, pixels: &[u8]) {
        if pixels.is_empty() {
            return;
        }
        let stride = self.atlas.width as usize;
        let rows = self.pixels[y as usize * stride..].chunks_exact_mut(stride);
        for (row, pixels) in rows.zip(pixels.chunks_exact(width)) {
            row[x as usize..][..width].copy_from_slice(pixels);
        }
        let changed = y..y + (pixels.len() / width) as i32;
        self.dirty = if self.dirty.is_empty() {
            changed
        } else {
            self.dirty.start.min(changed.start)..self.dirty.end.max(changed.end)
        };
    }

    fn glyph(
        &mut self,
        character: char,
        size: FontSize,
        pixels: Pixels,
    ) -> Result<Glyph, TextureFull> {
        let key = (character, size);
        let mut glyph = match self.glyphs.get(&key) {
            Some(&glyph) => glyph,
            None => {
                let index = self.font.glyph_index(character);
                let scale = self.font.scale_for_em(size.pixels());
                let advance = scale * f32::from(self.font.advance(index)) * 10.0;
                Glyph {
                    index,
                    advance: advance as i16,
                    area: self.font.pixel_box(index, scale),
                    texture: None,
                }
            }
        };
        if pixels == Pixels::Needed && glyph.texture.is_none() {
            let area = glyph.area;
            let (width, height) = (area.width + PADDING * 2, area.height + PADDING * 2);
            let place = self.atlas.add(width, height).ok_or(TextureFull)?;
            let scale = self.font.scale_for_em(size.pixels());
            let coverage = self.font.coverage(glyph.index, scale, area);
            let inner = [place[0] + PADDING, place[1] + PADDING];
            self.write(inner, area.width as usize, &coverage);
            glyph.texture = Some(place);
        }
        self.glyphs.insert(key, glyph);
        Ok(glyph)
    }

    fn vertical_offset(&self, size: FontSize, align: VerticalAlign) -> f32 {
        let part = match align {
            VerticalAlign::Top => self.ascender,
            VerticalAlign::Middle => (self.ascender + self.descender) / 2.0,
        };
        part * f32::from(size.0) / 10.0
    }

    /// The distance from the top of a line to its bottom.
    pub fn line_height(&self, size: FontSize) -> f32 {
        (self.ascender - self.descender) * f32::from(size.0) / 10.0
    }
}

/// The position after the last glyph.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pen {
    size: FontSize,
    pub x: f32,
    y: f32,
    previous: Option<u16>,
}

impl Pen {
    pub fn new(glyphs: &Glyphs<'_>, size: FontSize, x: f32, y: f32, align: VerticalAlign) -> Self {
        Self {
            size,
            x,
            y: y + glyphs.vertical_offset(size, align),
            previous: None,
        }
    }

    /// Moves over a character. The pen stays where it is when the texture is full.
    pub fn advance(
        &mut self,
        glyphs: &mut Glyphs<'_>,
        character: char,
        pixels: Pixels,
    ) -> Result<Quad, TextureFull> {
        let glyph = glyphs.glyph(character, self.size, pixels)?;
        if let Some(previous) = self.previous {
            let kerning = f32::from(glyphs.font.kerning(previous, glyph.index));
            let scale = glyphs.font.scale_for_em(self.size.pixels());
            self.x += (kerning * scale + 0.5) as i32 as f32;
        }
        self.previous = Some(glyph.index);

        // One pixel of the padding belongs to the quad.
        let border = PADDING - 1;
        let left = floorf(self.x + (glyph.area.left - border) as f32);
        let top = floorf(self.y + (glyph.area.top - border) as f32);
        let width = glyph.area.width + border * 2;
        let height = glyph.area.height + border * 2;
        self.x += (f32::from(glyph.advance) / 10.0 + 0.5) as i32 as f32;

        let [u, v] = glyph.texture.unwrap_or_default().map(|start| start + 1);
        let across = 1.0 / glyphs.atlas.width as f32;
        let down = 1.0 / glyphs.atlas.height as f32;
        Ok(Quad {
            position: [left, top, left + width as f32, top + height as f32],
            texture: [
                u as f32 * across,
                v as f32 * down,
                (u + width) as f32 * across,
                (v + height) as f32 * down,
            ],
        })
    }
}

/// A line of wrapped text, as ranges of bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Row {
    pub start: usize,
    pub end: usize,
    /// Where the next line starts.
    pub next: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Space,
    Newline,
    Character,
    /// A character after which a line may end.
    Cjk,
}

impl Kind {
    fn new(character: char, previous: Option<char>) -> Self {
        match character {
            '\t' | '\x0b' | '\x0c' | ' ' | '\u{a0}' => Self::Space,
            '\n' if previous == Some('\r') => Self::Space,
            '\r' if previous == Some('\n') => Self::Space,
            '\n' | '\r' | '\u{85}' => Self::Newline,
            '\u{4e00}'..='\u{9fff}'
            | '\u{3000}'..='\u{30ff}'
            | '\u{ff00}'..='\u{ffef}'
            | '\u{1100}'..='\u{11ff}'
            | '\u{3130}'..='\u{318f}'
            | '\u{ac00}'..='\u{d7af}' => Self::Cjk,
            _ => Self::Character,
        }
    }

    fn is_visible(self) -> bool {
        matches!(self, Self::Character | Self::Cjk)
    }
}

/// The line that [`break_lines`] works on.
#[derive(Clone, Copy, Debug)]
struct Current {
    start: usize,
    start_x: f32,
    /// After the last visible character.
    end: usize,
    /// Where the line may end, or its start when there was no such place yet.
    break_end: usize,
    word_start: usize,
    word_start_x: f32,
}

/// The number of lines that are measured at once. Every batch starts at 0 again, which matters for
/// the rounding.
pub(crate) const ROW_BATCH: usize = 2;

/// Splits off the next lines. No lines are left when there are none in `rows`.
pub(crate) fn break_lines(
    glyphs: &mut Glyphs<'_>,
    size: FontSize,
    width: f32,
    text: &str,
    rows: &mut Vec<Row>,
) {
    rows.clear();
    let mut pen = Pen::new(glyphs, size, 0.0, 0.0, VerticalAlign::Top);
    let mut current: Option<Current> = None;
    let mut previous = None;
    let mut previous_kind = Kind::Space;

    for (at, character) in text.char_indices() {
        let next = at + character.len_utf8();
        let x = pen.x;
        // Only the pixels need room.
        let _ = pen.advance(glyphs, character, Pixels::Unneeded);
        let kind = Kind::new(character, previous);

        if kind == Kind::Newline {
            let (start, end) = current.map_or((at, at), |line| (line.start, line.end));
            rows.push(Row { start, end, next });
            if rows.len() == ROW_BATCH {
                return;
            }
            current = None;
        } else if let Some(line) = &mut current {
            if kind.is_visible() {
                line.end = next;
            }
            if previous_kind.is_visible() && kind == Kind::Space || kind == Kind::Cjk {
                line.break_end = at;
            }
            if previous_kind == Kind::Space && kind.is_visible() || kind == Kind::Cjk {
                line.word_start = at;
                line.word_start_x = x;
            }
            if kind.is_visible() && pen.x - line.start_x > width {
                let is_one_word = line.break_end == line.start;
                let (end, start, start_x) = if is_one_word {
                    (at, at, x)
                } else {
                    (line.break_end, line.word_start, line.word_start_x)
                };
                rows.push(Row {
                    start: line.start,
                    end,
                    next: start,
                });
                if rows.len() == ROW_BATCH {
                    return;
                }
                *line = Current {
                    start,
                    start_x,
                    end: next,
                    break_end: start,
                    word_start: start,
                    word_start_x: start_x,
                };
            }
        } else if kind.is_visible() {
            current = Some(Current {
                start: at,
                start_x: x,
                end: next,
                break_end: at,
                word_start: at,
                word_start_x: x,
            });
        }
        previous = Some(character);
        previous_kind = kind;
    }

    if let Some(line) = current {
        rows.push(Row {
            start: line.start,
            end: line.end,
            next: text.len(),
        });
    }
}
