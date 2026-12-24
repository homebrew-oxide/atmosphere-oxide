// SPDX-License-Identifier: IJG
// Copyright (C) 1991-2020, Thomas G. Lane, Guido Vollbeding.

//! Conversion between RGB and YCbCr.

const SCALE_BITS: u32 = 16;
const HALF: i32 = 1 << (SCALE_BITS - 1);
const CENTER: i32 = 128;

/// Returns a constant with [`SCALE_BITS`] bits after the point.
const fn fix(value: f64) -> i32 {
    (value * (1 << SCALE_BITS) as f64 + 0.5) as i32
}

#[doc(alias = "ycc_rgb_convert")]
pub(crate) const fn to_rgb(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    const RED: i32 = fix(1.40200);
    const GREEN_FROM_CB: i32 = fix(0.34414);
    const GREEN_FROM_CR: i32 = fix(0.71414);
    const BLUE: i32 = fix(1.77200);

    let [y, cb, cr] = [y as i32, cb as i32 - CENTER, cr as i32 - CENTER];
    [
        clamp(y + ((RED * cr + HALF) >> SCALE_BITS)),
        clamp(y + ((HALF - GREEN_FROM_CB * cb - GREEN_FROM_CR * cr) >> SCALE_BITS)),
        clamp(y + ((BLUE * cb + HALF) >> SCALE_BITS)),
    ]
}

const fn clamp(value: i32) -> u8 {
    match value {
        ..0 => 0,
        0..=0xFF => value as u8,
        _ => 0xFF,
    }
}

#[doc(alias = "rgb_ycc_convert")]
pub(crate) const fn from_rgb([red, green, blue]: [u8; 3]) -> [u8; 3] {
    /// The part below one half makes sure that the largest result is 255.
    const OFFSET: i32 = (CENTER << SCALE_BITS) + HALF - 1;
    const Y: [i32; 3] = [fix(0.29900), fix(0.58700), fix(0.11400)];
    const CB: [i32; 3] = [-fix(0.16874), -fix(0.33126), fix(0.50000)];
    const CR: [i32; 3] = [fix(0.50000), -fix(0.41869), -fix(0.08131)];

    let [red, green, blue] = [red as i32, green as i32, blue as i32];
    let [y, cb, cr] = [
        Y[0] * red + Y[1] * green + Y[2] * blue + HALF,
        CB[0] * red + CB[1] * green + CB[2] * blue + OFFSET,
        CR[0] * red + CR[1] * green + CR[2] * blue + OFFSET,
    ];
    [
        (y >> SCALE_BITS) as u8,
        (cb >> SCALE_BITS) as u8,
        (cr >> SCALE_BITS) as u8,
    ]
}
