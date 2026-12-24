// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Puts a picture into `package3` as the boot screen, like
//! `insert_splash_screen.py`.
//!
//! The picture is a BMP file without compression, with 24 or 32 bits for each
//! pixel.

use ams_pack::fields::get_u32;
use ams_pack::{Error, Result};

use crate::package3::{SIZE, SPLASH, SPLASH_SIZE};

/// The screen is upright in memory, so a picture for the console held as usual
/// is turned.
const WIDTH: usize = 720;
const HEIGHT: usize = 1280;
/// The number of pixels from one row to the next.
const STRIDE: usize = 768;

/// The pixels of a BMP file, from the top, as blue, green, red and alpha.
struct Picture {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 4]>,
}

fn picture(file: &[u8]) -> Result<Picture> {
    if !file.starts_with(b"BM") {
        return Err(Error::new("the picture is not a BMP file"));
    }
    let data = get_u32(file, 10)? as usize;
    let header = get_u32(file, 14)?;
    let width = get_u32(file, 18)? as i32;
    let height = get_u32(file, 22)? as i32;
    // The number of planes, which is 1, and the number of bits.
    let bits = get_u32(file, 26)? >> 16;
    let compression = get_u32(file, 30)?;

    // With compression 3, the header or the words behind it say which bits are
    // which color.
    let masked = compression == 3;
    let has_alpha = masked && header >= 56 && get_u32(file, 66)? == 0xFF00_0000;
    let supported = match (bits, compression) {
        (24 | 32, 0) => true,
        (32, 3) => {
            [get_u32(file, 54)?, get_u32(file, 58)?, get_u32(file, 62)?]
                == [0x00FF_0000, 0x0000_FF00, 0x0000_00FF]
        }
        _ => false,
    };
    let (width, lines) = (
        width.unsigned_abs() as usize,
        height.unsigned_abs() as usize,
    );
    if header < 40 || !supported || !matches!((width, lines), (1280, 720) | (720, 1280)) {
        return Err(Error::new(
            "the picture must be 1280x720 or 720x1280 with 24 or 32 bits and no compression",
        ));
    }

    let size = bits as usize / 8;
    let row = (width * size).next_multiple_of(4);
    let rows = file
        .get(data..)
        .and_then(|rest| rest.get(..row * lines))
        .ok_or_else(|| Error::new("the picture is too short"))?;
    let mut pixels = Vec::with_capacity(width * lines);
    for index in 0..lines {
        // A positive height means that the bottom row is first.
        let index = if height > 0 { lines - 1 - index } else { index };
        pixels.extend(
            rows[index * row..][..width * size]
                .chunks_exact(size)
                .map(|pixel| {
                    let alpha = if has_alpha { pixel[3] } else { 0xFF };
                    [pixel[0], pixel[1], pixel[2], alpha]
                }),
        );
    }
    Ok(Picture {
        width,
        height: lines,
        pixels,
    })
}

fn screen(picture: &Picture) -> Vec<u8> {
    let mut out = vec![0; SPLASH_SIZE];
    let (pixels, _) = out.as_chunks_mut::<4>();
    for (y, row) in pixels.chunks_mut(STRIDE).enumerate() {
        for (x, pixel) in row[..WIDTH].iter_mut().enumerate() {
            let at = if picture.height == HEIGHT {
                y * WIDTH + x
            } else {
                // A quarter turn counterclockwise.
                x * picture.width + (picture.width - 1 - y)
            };
            *pixel = picture.pixels[at];
        }
    }
    out
}

/// Replaces the boot screen of `package3` with the picture of a BMP file.
pub fn insert(package3: &mut [u8], bmp: &[u8]) -> Result<()> {
    if package3.len() != SIZE || !package3.starts_with(b"PK31") {
        return Err(Error::new("the file is not package3"));
    }
    package3[SPLASH..SPLASH + SPLASH_SIZE].copy_from_slice(&screen(&picture(bmp)?));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A black picture with one blue and one red pixel, bottom row first.
    fn bmp(width: usize, height: usize) -> Vec<u8> {
        let row = (width * 3).next_multiple_of(4);
        let mut file = vec![0; 54 + row * height];
        file[..2].copy_from_slice(b"BM");
        for (at, value) in [(10, 54), (14, 40), (18, width), (22, height)] {
            ams_pack::fields::put_u32(&mut file, at, value as u32);
        }
        file[26] = 1;
        file[28] = 24;
        let top = 54 + row * (height - 1);
        // Top left is blue, top right is red.
        file[top] = 0xFF;
        file[top + (width - 1) * 3 + 2] = 0xFF;
        file
    }

    fn pixel(package3: &[u8], x: usize, y: usize) -> &[u8] {
        &package3[SPLASH + (y * STRIDE + x) * 4..][..4]
    }

    fn inserted(width: usize, height: usize) -> Vec<u8> {
        let mut package3 = vec![0xCC; SIZE];
        package3[..4].copy_from_slice(b"PK31");
        insert(&mut package3, &bmp(width, height)).unwrap();
        assert_eq!(package3[SPLASH - 1], 0xCC);
        assert_eq!(package3[SPLASH + SPLASH_SIZE], 0xCC);
        package3
    }

    #[test]
    fn upright_picture_is_copied() {
        let out = inserted(720, 1280);
        assert_eq!(pixel(&out, 0, 0), [0xFF, 0, 0, 0xFF]);
        assert_eq!(pixel(&out, 719, 0), [0, 0, 0xFF, 0xFF]);
        assert_eq!(pixel(&out, 720, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn wide_picture_is_turned() {
        let out = inserted(1280, 720);
        assert_eq!(pixel(&out, 0, 0), [0, 0, 0xFF, 0xFF]);
        assert_eq!(pixel(&out, 0, 1279), [0xFF, 0, 0, 0xFF]);
    }

    #[test]
    fn wrong_size_is_refused() {
        let mut package3 = vec![0; SIZE];
        package3[..4].copy_from_slice(b"PK31");
        assert!(insert(&mut package3, &bmp(640, 480)).is_err());
    }
}
