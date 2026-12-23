// SPDX-License-Identifier: MIT
// Copyright (c) 2017 Sean Barrett

use ams_truetype::{Font, PixelBox, test_font};

#[test]
fn metrics_are_in_units_of_the_font() {
    let data = test_font();
    let font = Font::parse(&data).unwrap();
    assert_eq!((font.ascent(), font.descent()), (800, -200));
    assert_eq!((font.line_gap(), font.units_per_em()), (100, 1000));
    assert_eq!(font.scale_for_em(20.0), 0.02);
    assert_eq!(font.scale_for_height(25.0), 0.025);

    let [a, v] = ['A', 'V'].map(|character| font.glyph_index(character));
    assert_eq!((a, v), (34, 55));
    assert_eq!((font.advance(a), font.advance(v)), (600, 400));
    assert_eq!((font.kerning(a, v), font.kerning(v, a)), (-80, 0));
    assert!(Font::parse(&data[..100]).is_err());
}

#[test]
fn glyphs_without_an_outline_are_empty() {
    let data = test_font();
    let font = Font::parse(&data).unwrap();
    let space = font.glyph_index(' ');
    assert_eq!(font.advance(space), 450);
    let area = font.pixel_box(space, 0.02);
    assert_eq!(area, PixelBox::default());
    assert!(font.coverage(space, 0.02, area).is_empty());
    // The same for a number that no glyph has.
    let area = font.pixel_box(5000, 0.02);
    assert_eq!(area, PixelBox::default());
    assert!(font.coverage(5000, 0.02, area).is_empty());
}

#[test]
fn missing_characters_show_the_first_glyph() {
    let data = test_font();
    let font = Font::parse(&data).unwrap();
    assert_eq!(font.glyph_index('\u{3042}'), 0);
    // A box from 50 to 350 and up to 700, with a hole from 100 to 300 and from 50 to 650.
    let area = font.pixel_box(0, 0.01);
    let expected = PixelBox {
        left: 0,
        top: -7,
        width: 4,
        height: 7,
    };
    assert_eq!(area, expected);
    let pixels = font.coverage(0, 0.01, area);
    let rows: Vec<&[u8]> = pixels.chunks(4).collect();
    assert_eq!(rows[0], [0x80, 0x80, 0x80, 0x80]);
    assert_eq!(rows[1], [0x80, 0, 0, 0x80]);
    assert_eq!(rows[6], rows[0]);
}

#[test]
fn coverage_is_the_area_inside_of_the_outline() {
    let data = test_font();
    let font = Font::parse(&data).unwrap();
    let scale = 0.05;
    let glyph = font.glyph_index('A');
    let area = font.pixel_box(glyph, scale);
    let pixels = font.coverage(glyph, scale, area);
    assert_eq!(pixels.len(), (area.width * area.height) as usize);
    let covered = pixels.iter().map(|&pixel| f32::from(pixel)).sum::<f32>() / 255.0;
    // A triangle with a base of 500 units and a height of 700.
    let expected = 500.0 * 700.0 / 2.0 * scale * scale;
    assert!((covered - expected).abs() < 0.5);
}

/// The pixels are the ones that stb_truetype makes from the same font.
#[test]
fn curves_look_like_the_ones_of_the_original() {
    let data = test_font();
    let font = Font::parse(&data).unwrap();
    let glyph = font.glyph_index('o');
    let scale = font.scale_for_em(20.0);
    let area = font.pixel_box(glyph, scale);
    let expected = PixelBox {
        left: 1,
        top: -10,
        width: 6,
        height: 10,
    };
    assert_eq!(area, expected);
    #[rustfmt::skip]
    let expected = [
        0x00, 0x72, 0xDC, 0xDC, 0x71, 0x00,
        0x4F, 0xFF, 0xFF, 0xFF, 0xFF, 0x4D,
        0xAF, 0xFF, 0xFF, 0xFF, 0xFF, 0xAD,
        0xDD, 0xFF, 0xFF, 0xFF, 0xFF, 0xDA,
        0xF4, 0xFF, 0xFF, 0xFF, 0xFF, 0xEF,
        0xF4, 0xFF, 0xFF, 0xFF, 0xFF, 0xEF,
        0xDE, 0xFF, 0xFF, 0xFF, 0xFF, 0xD9,
        0xB1, 0xFF, 0xFF, 0xFF, 0xFF, 0xAD,
        0x51, 0xFF, 0xFF, 0xFF, 0xFF, 0x4D,
        0x00, 0x76, 0xE1, 0xE0, 0x73, 0x00,
    ];
    assert_eq!(font.coverage(glyph, scale, area), expected);
}
