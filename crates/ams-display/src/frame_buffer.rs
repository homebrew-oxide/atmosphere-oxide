// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

/// The size of the picture when the console lies on its side, as in handheld
/// mode.
pub const WIDTH: usize = 1280;
pub const HEIGHT: usize = 720;

/// The distance between two columns of the picture in memory.
///
/// The panel is mounted upright, so a line of the panel is a column of the
/// picture.
#[doc(alias = "FrameBufferHeight")]
pub const STRIDE: usize = 768;

#[doc(alias = "FrameBufferSize")]
pub const PIXEL_COUNT: usize = WIDTH * STRIDE;

/// The memory that the display controller shows, with pixels as `0xAARRGGBB`.
pub struct FrameBuffer {
    pixels: &'static mut [u32; PIXEL_COUNT],
    device_address: u32,
}

impl FrameBuffer {
    /// # Safety
    ///
    /// The display controller must find `pixels` at `device_address`, and there
    /// must be no secret at that address if it finds something else.
    pub const unsafe fn new(pixels: &'static mut [u32; PIXEL_COUNT], device_address: u32) -> Self {
        Self {
            pixels,
            device_address,
        }
    }

    pub(crate) const fn device_address(&self) -> u32 {
        self.device_address
    }

    /// Returns the picture as the panel shows it, which is turned by 90
    /// degrees. The first pixel is at the bottom left of the picture.
    pub const fn pixels(&self) -> &[u32; PIXEL_COUNT] {
        self.pixels
    }

    pub const fn pixels_mut(&mut self) -> &mut [u32; PIXEL_COUNT] {
        self.pixels
    }

    pub fn clear(&mut self) {
        self.pixels.fill(0);
    }

    /// Changes a pixel, counted from the top left. Pixels outside of the memory
    /// are ignored.
    ///
    /// The first column does not exist, because upstream counts from one here.
    pub fn set_pixel(&mut self, x: usize, y: usize, color: u32) {
        if (1..=WIDTH).contains(&x) && y < STRIDE {
            self.pixels[(WIDTH - x) * STRIDE + y] = color;
        }
    }

    /// Draws an image with `width` pixels in each line and cuts off what does
    /// not fit.
    ///
    /// # Panics
    ///
    /// Panics if `width` is zero.
    pub fn draw_image(&mut self, x: usize, y: usize, width: usize, image: &[u32]) {
        for (line, pixels) in image.chunks(width).enumerate() {
            for (column, color) in pixels.iter().enumerate() {
                self.set_pixel(x + column, y + line, *color);
            }
        }
    }
}

impl fmt::Debug for FrameBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FrameBuffer({:#x})", self.device_address)
    }
}

#[cfg(test)]
pub mod tests {
    use std::boxed::Box;
    use std::vec;

    use super::*;

    pub fn frame_buffer() -> FrameBuffer {
        let pixels = vec![0; PIXEL_COUNT].into_boxed_slice();
        let pixels: Box<[u32; PIXEL_COUNT]> = pixels.try_into().unwrap();
        // SAFETY: There is no display controller in tests.
        unsafe { FrameBuffer::new(Box::leak(pixels), 0xC040_0000) }
    }

    #[test]
    fn turns_the_picture() {
        let mut buffer = frame_buffer();
        buffer.set_pixel(WIDTH, 0, 1);
        buffer.set_pixel(1, HEIGHT - 1, 2);
        assert_eq!(buffer.pixels()[0], 1);
        assert_eq!(buffer.pixels()[(WIDTH - 1) * STRIDE + HEIGHT - 1], 2);
    }

    #[test]
    fn cuts_images_off() {
        let mut buffer = frame_buffer();
        buffer.draw_image(WIDTH - 1, STRIDE - 1, 3, &[1, 2, 3, 4, 5, 6]);
        buffer.draw_image(0, 0, 2, &[7, 8]);
        let drawn = |color| buffer.pixels().iter().position(|pixel| *pixel == color);
        assert_eq!(drawn(1), Some(2 * STRIDE - 1));
        assert_eq!(drawn(2), Some(STRIDE - 1));
        assert_eq!((drawn(3), drawn(4), drawn(7)), (None, None, None));
        assert_eq!(drawn(8), Some((WIDTH - 1) * STRIDE));
    }
}
