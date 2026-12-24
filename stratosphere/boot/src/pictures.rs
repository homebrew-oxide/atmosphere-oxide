// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The pictures that the program shows. They are drawings of Atmosphere.

use core::cmp::Ordering;

use ams_display::FrameBuffer;

pub(crate) use crate::pictures_tables::{CHARGING, CHARGING_RED, LOW_BATTERY, SPLASH};

/// A picture and its place on the display.
///
/// Neighbors with the same color are stored as one run.
pub(crate) struct Picture {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub colors: &'static [u32],
    /// The length of each run and the index of its color.
    pub runs: &'static [(u8, u8)],
}

impl Picture {
    /// Returns the colors of the pixels, line by line.
    fn pixels(&self) -> impl Iterator<Item = u32> {
        self.runs.iter().flat_map(|(length, color)| {
            core::iter::repeat_n(self.colors[usize::from(*color)], usize::from(*length))
        })
    }

    pub fn draw(&self, frame_buffer: &mut FrameBuffer) {
        self.draw_with(self.pixels(), frame_buffer);
    }

    /// Draws other pixels in the place of the picture.
    fn draw_with(&self, pixels: impl Iterator<Item = u32>, frame_buffer: &mut FrameBuffer) {
        for (index, color) in pixels.enumerate() {
            let (line, column) = (index / self.width, index % self.width);
            frame_buffer.set_pixel(self.x + column, self.y + line, color);
        }
    }
}

/// The part of [`CHARGING`] that shows how full the battery is.
mod meter {
    pub const X: usize = 7;
    pub const Y: usize = 8;
    pub const WIDTH: usize = 31;
    pub const HEIGHT: usize = 12;
}

/// Draws a battery that charges, with a percentage from 1 to 100.
pub(crate) fn draw_charging(percentage: i32, frame_buffer: &mut FrameBuffer) {
    CHARGING.draw_with(charging_pixels(percentage), frame_buffer);
}

#[doc(alias = "FillBatteryMeter")]
fn charging_pixels(percentage: i32) -> impl Iterator<Item = u32> {
    const BLACK: u32 = 0xFF00_0000;

    let picture = if percentage <= 15 {
        &CHARGING_RED
    } else {
        &CHARGING
    };
    let empty = 1.0 - (0.0404 + 0.0096 * f64::from(percentage));
    let empty = (meter::WIDTH as f64 * empty + 0.5) as usize;
    let last = meter::WIDTH - 1 - empty.min(meter::WIDTH - 1);

    let mut edge = BLACK;
    picture.pixels().enumerate().map(move |(index, color)| {
        let (line, column) = (index / picture.width, index % picture.width);
        let line = line.checked_sub(meter::Y);
        let column = column.checked_sub(meter::X);
        let (Some(0..meter::HEIGHT), Some(column @ 0..meter::WIDTH)) = (line, column) else {
            return color;
        };
        if column == 0 {
            edge = color;
        }
        match column.cmp(&last) {
            Ordering::Less => color,
            // The last column has the same rounded corners as the first one.
            Ordering::Equal => edge,
            Ordering::Greater => BLACK,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the FNV-1a hash of the pixels. The expected ones are from upstream's code.
    fn hash(pixels: impl IntoIterator<Item = u32>) -> u32 {
        let bytes = pixels.into_iter().flat_map(u32::to_le_bytes);
        bytes.fold(0x811C_9DC5, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        })
    }

    #[test]
    fn pictures_are_complete() {
        for (picture, height, expected) in [
            (&SPLASH, 172, 0x71E8_15CA),
            (&LOW_BATTERY, 28, 0x2E4B_5234),
            (&CHARGING, 28, 0x6CEE_1089),
            (&CHARGING_RED, 28, 0x124F_41AC),
        ] {
            assert_eq!(picture.pixels().count(), picture.width * height);
            assert_eq!(hash(picture.pixels()), expected);
        }
    }

    #[test]
    fn battery_fills_up() {
        for (percentage, expected) in [
            (1, 0xD402_3880),
            (15, 0xC43D_E730),
            (16, 0xD9B3_5590),
            (50, 0x5362_2BE8),
            (99, 0xED5C_F444),
            (100, 0xED5C_F444),
        ] {
            assert_eq!(hash(charging_pixels(percentage)), expected, "{percentage}");
        }
    }
}
