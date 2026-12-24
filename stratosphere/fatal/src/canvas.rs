// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Pixels and text in the layout that the display reads.

use core::fmt;

use ams_truetype::Font;

#[doc(alias = "FatalScreenWidth")]
pub const WIDTH: u32 = 1280;
#[doc(alias = "FatalScreenHeight")]
pub const HEIGHT: u32 = 720;

/// Blocks of the image are 128 rows high, so there are some more rows than on the screen.
const ROWS: u32 = HEIGHT.next_multiple_of(128);
/// The number of pixels in the memory of an image.
#[doc(alias = "FrameBufferRequiredSizeBytes")]
pub const PIXEL_COUNT: usize = (WIDTH * ROWS) as usize;

pub const WHITE: u16 = 0xFFFF;

/// Returns the place of a pixel in the memory.
///
/// The hardware stores blocks of 32 by 128 pixels. Their bits are in another order than in rows.
#[doc(alias = "GetPixelOffset")]
pub const fn pixel_offset(x: u32, y: u32) -> usize {
    let block = x / 32 + y / 128 * (WIDTH / 32);
    let rest = (y % 128 / 8) << 8
        | (x % 32 / 16) << 7
        | (y % 8 / 2) << 5
        | (x % 16 / 8) << 4
        | (y % 2) << 3
        | (x % 8);
    (block << 12 | rest) as usize
}

/// Splits a color into red, green and blue with 8 bits.
fn split(color: u16) -> [u32; 3] {
    let color = u32::from(color);
    let (red, green, blue) = (color >> 11, color >> 5 & 0x3F, color & 0x1F);
    [
        red << 3 | red >> 2,
        green << 2 | green >> 4,
        blue << 3 | blue >> 2,
    ]
}

fn blend(color: u16, background: u16, alpha: u8) -> u16 {
    let alpha = u32::from(alpha);
    let (color, background) = (split(color), split(background));
    let [red, green, blue] = core::array::from_fn(|index| {
        (alpha * color[index] + (0xFF - alpha) * background[index]) / 0xFF
    });
    (red >> 3 << 11 | green >> 2 << 5 | blue >> 3) as u16
}

/// An image with a place where the next text goes. A line feed goes back to the start of the line.
#[derive(Debug)]
pub struct Canvas<'a> {
    pixels: &'a mut [u16],
    font: &'a Font<'a>,
    /// Pixels for each unit of the font.
    scale: f32,
    line_height: f32,
    /// The width of all characters in numbers.
    monospace_advance: u32,
    line_x: u32,
    x: u32,
    y: u32,
}

impl<'a> Canvas<'a> {
    /// # Panics
    ///
    /// Panics if there are less than [`PIXEL_COUNT`] pixels.
    #[doc(alias = "ConfigureFontFramebuffer")]
    pub fn new(pixels: &'a mut [u16], font: &'a Font<'a>) -> Self {
        let mut canvas = Self {
            pixels: &mut pixels[..PIXEL_COUNT],
            font,
            scale: 0.0,
            line_height: 0.0,
            monospace_advance: 0,
            line_x: 0,
            x: 0,
            y: 0,
        };
        canvas.set_font_size(16.0);
        canvas
    }

    pub fn fill(&mut self, color: u16) {
        self.pixels.fill(color);
    }

    /// Changes a pixel, if it is on the screen.
    fn change(&mut self, x: u32, y: u32, change: impl FnOnce(u16) -> u16) {
        if x < WIDTH && y < HEIGHT {
            let pixel = &mut self.pixels[pixel_offset(x, y)];
            *pixel = change(*pixel);
        }
    }

    pub fn set_pixel(&mut self, x: u32, y: u32, color: u16) {
        self.change(x, y, |_| color);
    }

    #[doc(alias = "SetFontSize")]
    pub fn set_font_size(&mut self, size: f32) {
        self.scale = self.font.scale_for_height(size * 1.375);
        self.line_height = f32::from(self.font.ascent()) * self.scale * 1.125;
        self.monospace_advance = self.advance(self.font.glyph_index('A'));
    }

    #[doc(alias = "GetX")]
    pub fn x(&self) -> u32 {
        self.x
    }

    #[doc(alias = "GetY")]
    pub fn y(&self) -> u32 {
        self.y
    }

    /// Moves to a place, which is also the start of the next lines.
    #[doc(alias = "SetPosition")]
    pub fn move_to(&mut self, x: u32, y: u32) {
        self.line_x = x;
        self.x = x;
        self.y = y;
    }

    /// Goes to the start of the line and down by a part of the height of a line.
    #[doc(alias = "AddSpacingLines")]
    pub fn skip_lines(&mut self, count: f32) {
        self.x = self.line_x;
        self.y += (self.line_height * count) as u32;
    }

    fn advance(&self, glyph: u16) -> u32 {
        (f32::from(self.font.advance(glyph)) * self.scale) as u32
    }

    #[doc(alias = "DrawCodePoint")]
    fn draw_glyph(&mut self, glyph: u16, x: u32) {
        let area = self.font.pixel_box(glyph, self.scale);
        let coverage = self.font.coverage(glyph, self.scale, area);
        let left = x.wrapping_add_signed(area.left);
        let top = self.y.wrapping_add_signed(area.top);
        for (y, row) in (0..).zip(coverage.chunks_exact(area.width.max(1) as usize)) {
            for (x, &alpha) in (0..).zip(row) {
                self.change(left.wrapping_add(x), top.wrapping_add(y), |background| {
                    blend(WHITE, background, alpha)
                });
            }
        }
    }

    #[doc(alias = "DrawString")]
    fn draw(&mut self, text: &str, monospace_advance: Option<u32>) {
        for character in text.chars() {
            if character == '\n' {
                self.x = self.line_x;
                self.y = (self.y as f32 + self.line_height) as u32;
                continue;
            }
            let glyph = self.font.glyph_index(character);
            let width = self.advance(glyph);
            let advance = monospace_advance.unwrap_or(width);
            self.draw_glyph(glyph, self.x + advance.saturating_sub(width) / 2);
            self.x += advance;
        }
    }

    /// Writes text in which all characters have the same width.
    #[doc(alias = "PrintMonospaceU64")]
    #[doc(alias = "PrintMonospaceU32")]
    #[doc(alias = "PrintMonospaceBlank")]
    pub fn write_monospace(&mut self, text: &str) {
        self.draw(text, Some(self.monospace_advance));
    }
}

impl fmt::Write for Canvas<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.draw(text, None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The formula of upstream, which comes from the manual of the chip.
    fn offset_of_upstream(x: u32, y: u32) -> u32 {
        let mut offset = ((y & 127) / 16) + (x / 32 * 8) + ((y / 16 / 8) * ((WIDTH / 2) / 16 * 8));
        offset *= 16 * 16 * 4;
        offset += ((y % 16) / 8) * 512
            + ((x % 32) / 16) * 256
            + ((y % 8) / 2) * 64
            + ((x % 16) / 8) * 32
            + (y % 2) * 16
            + (x % 8) * 2;
        offset / 2
    }

    #[test]
    fn pixels_are_where_upstream_puts_them() {
        for (x, y) in (0..ROWS).flat_map(|y| (0..WIDTH).map(move |x| (x, y))) {
            assert_eq!(pixel_offset(x, y) as u32, offset_of_upstream(x, y));
        }
    }

    #[test]
    fn colors_blend_in_eight_bits() {
        assert_eq!(blend(WHITE, 0, 0), 0);
        assert_eq!(blend(WHITE, 0x39C9, 0), 0x39C9);
        assert_eq!(blend(0x1234, WHITE, 0xFF), 0x1234);
        assert_eq!(blend(WHITE, 0, 0x80), 0x8410);
    }
}
