// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Compares the pictures with those that upstream draws of the same crashes.

mod common;

use ams_fatal_server::canvas::{HEIGHT, PIXEL_COUNT, WIDTH, pixel_offset};
use ams_fatal_server::draw;
use ams_sf::TargetFirmware;
use common::*;
use stb_truetype::{Font, test_font};

/// Returns the pixels on the screen, row after row.
fn picture(name: &str) -> Vec<Vec<u16>> {
    let font = test_font();
    let font = Font::parse(&font).unwrap();
    let mut pixels = vec![0; PIXEL_COUNT];
    run(TargetFirmware::CURRENT, || {
        draw(&mut pixels, &font, &incident(name));
    });
    let row = |y| (0..WIDTH).map(|x| pixels[pixel_offset(x, y)]).collect();
    (0..HEIGHT).map(row).collect()
}

/// FNV-1a without the line that has the version of this release.
fn hash(picture: &[Vec<u16>]) -> u64 {
    let rows = picture[..100].iter().chain(&picture[130..]).flatten();
    let bytes = rows.flat_map(|pixel| pixel.to_le_bytes());
    bytes.fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3)
    })
}

#[test]
fn pictures_are_those_of_upstream() {
    for (name, expected) in [
        ("aarch64", 0x1652_B4CF_9F5F_1769),
        ("aarch32", 0x8C56_8D92_3A4C_BEFB),
        ("version", 0x36C0_9972_EE83_8678),
        ("quest", 0x8731_D33A_5B1E_7232),
    ] {
        assert_eq!(hash(&picture(name)), expected, "{name}");
    }
}

#[test]
fn the_message_starts_with_four_lines() {
    let picture = picture("version");
    let background = picture[0][0];
    let has_text = |&y: &usize| {
        let mut left_half = picture[y][..WIDTH as usize / 2].iter();
        left_half.any(|&pixel| pixel != background)
    };
    let rows: Vec<usize> = (0..160).filter(has_text).collect();
    // The third line has the version, which the other test leaves out.
    let expected = [48, 76, 104, 152].map(|top| top..top + 16);
    let expected: Vec<usize> = expected
        .into_iter()
        .flatten()
        .filter(|&y| y < 160)
        .collect();
    assert_eq!(rows, expected);
}
