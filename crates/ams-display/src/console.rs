// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use crate::font::{GLYPH_HEIGHT, GLYPH_WIDTH, glyph};
use crate::{FrameBuffer, HEIGHT, WIDTH};

const TEXT_COLOR: u32 = 0xFFA0_A0A0;

const COLUMNS: usize = WIDTH / GLYPH_WIDTH;
const ROWS: usize = HEIGHT / GLYPH_HEIGHT;

/// Writes text into a frame buffer.
///
/// Long lines go on in the next one. Text below the end of the screen is lost.
#[derive(Debug)]
pub struct Console<'a> {
    frame_buffer: &'a mut FrameBuffer,
    column: usize,
    row: usize,
}

impl<'a> Console<'a> {
    pub(crate) fn new(frame_buffer: &'a mut FrameBuffer) -> Self {
        frame_buffer.clear();
        Self {
            frame_buffer,
            column: 1,
            row: 0,
        }
    }

    /// Moves to a row, for example to put text over an image.
    pub const fn set_row(&mut self, row: usize) {
        self.row = row;
        self.column = 1;
    }

    #[doc(alias = "PutChar")]
    fn put(&mut self, character: char) {
        match character {
            '\r' => self.column = 1,
            '\n' => self.start_row(),
            _ => {
                self.draw(character);
                self.column += 1;
                if self.column >= COLUMNS {
                    self.start_row();
                }
            }
        }
    }

    const fn start_row(&mut self) {
        self.column = 1;
        self.row = self.row.saturating_add(1);
    }

    fn draw(&mut self, character: char) {
        if self.row >= ROWS {
            return;
        }
        let (x, y) = (self.column * GLYPH_WIDTH, self.row * GLYPH_HEIGHT);
        for (line, bits) in glyph(character).iter().enumerate() {
            for column in 0..GLYPH_WIDTH {
                let is_set = bits & 0x80 >> column != 0;
                let color = if is_set { TEXT_COLOR } else { 0 };
                // Each line of a glyph has two lines on the screen.
                self.frame_buffer.set_pixel(x + column, y + 2 * line, color);
                self.frame_buffer
                    .set_pixel(x + column, y + 2 * line + 1, color);
            }
        }
    }
}

impl fmt::Write for Console<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        text.chars().for_each(|character| self.put(character));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use core::fmt::Write;
    use std::string::String;
    use std::vec::Vec;

    use super::*;
    use crate::frame_buffer::tests::frame_buffer;

    /// Reads the cell back as text.
    fn cell(buffer: &mut FrameBuffer, column: usize, row: usize) -> Vec<String> {
        let lines = (0..GLYPH_HEIGHT).step_by(2).map(|y| {
            let pixel = |x: usize| {
                let x = column * GLYPH_WIDTH + x;
                let index = (WIDTH - x) * crate::STRIDE + row * GLYPH_HEIGHT + y;
                if buffer.pixels()[index] == 0 {
                    '.'
                } else {
                    '#'
                }
            };
            (0..GLYPH_WIDTH).map(pixel).collect()
        });
        lines.collect()
    }

    #[test]
    fn draws_text() {
        let mut buffer = frame_buffer();
        let mut console = Console::new(&mut buffer);
        write!(console, "xx\rL\n\u{2603}").unwrap();
        let letter = cell(&mut buffer, 1, 0);
        assert_eq!(letter[0], ".#......");
        assert_eq!(letter[6], ".#####..");
        assert_eq!(letter[7], "........");
        // The place holder for characters that the font does not have.
        assert_eq!(cell(&mut buffer, 1, 1)[0], ".#####..");
        assert!(
            cell(&mut buffer, 3, 0)
                .iter()
                .all(|line| line == "........")
        );
    }

    #[test]
    fn wraps_and_stops_at_the_end() {
        let mut buffer = frame_buffer();
        let mut console = Console::new(&mut buffer);
        for _ in 0..COLUMNS - 1 {
            console.put('#');
        }
        assert_eq!((console.column, console.row), (1, 1));
        for _ in 0..100 {
            console.write_str("#\n").unwrap();
        }
        assert_eq!(console.row, 101);
        let is_below = |index: usize| index % crate::STRIDE >= ROWS * GLYPH_HEIGHT;
        let mut below = buffer.pixels().iter().enumerate();
        assert!(!below.any(|(index, pixel)| is_below(index) && *pixel != 0));
    }
}
