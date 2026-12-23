// SPDX-License-Identifier: MIT
// Copyright (c) 2017 Sean Barrett

use alloc::vec;
use alloc::vec::Vec;

const FIRST: u8 = b' ';
const LAST: u8 = b'~';
/// The missing glyph comes before the characters.
const GLYPHS: u16 = (LAST - FIRST) as u16 + 2;

/// A point and whether the outline goes through it.
type Point = (i16, i16, bool);

fn rectangle(left: i16, bottom: i16, right: i16, top: i16) -> Vec<Point> {
    vec![
        (left, bottom, true),
        (left, top, true),
        (right, top, true),
        (right, bottom, true),
    ]
}

/// The outline of a glyph, clockwise.
fn contours(character: Option<u8>, advance: u16) -> Vec<Vec<Point>> {
    let right = advance as i16 - 50;
    match character {
        None => {
            let mut hole = rectangle(100, 50, right - 50, 650);
            hole.reverse();
            vec![rectangle(50, 0, right, 700), hole]
        }
        Some(b' ') => vec![],
        Some(b'A') => vec![vec![(50, 0, true), (250, 700, true), (right, 0, true)]],
        Some(b'o') => vec![vec![
            (50, 1, false),
            (51, 500, false),
            (right, 499, false),
            (right - 1, 0, false),
        ]],
        // Blocks with different heights.
        Some(other) => {
            let top = 400 + i16::from(other % 4) * 100;
            vec![rectangle(50, 0, right, top)]
        }
    }
}

fn put(bytes: &mut Vec<u8>, values: &[i16]) {
    bytes.extend(values.iter().flat_map(|value| value.to_be_bytes()));
}

fn glyph(contours: &[Vec<Point>]) -> Vec<u8> {
    let points: Vec<Point> = contours.concat();
    if points.is_empty() {
        return vec![];
    }
    let range = |values: Vec<i16>| {
        let low = values.iter().min().copied().unwrap_or(0);
        (low, values.iter().max().copied().unwrap_or(0))
    };
    let (left, right) = range(points.iter().map(|point| point.0).collect());
    let (bottom, top) = range(points.iter().map(|point| point.1).collect());
    let mut bytes = vec![];
    put(
        &mut bytes,
        &[contours.len() as i16, left, bottom, right, top],
    );
    let mut end = -1;
    for contour in contours {
        end += contour.len() as i16;
        put(&mut bytes, &[end]);
    }
    put(&mut bytes, &[0]);
    bytes.extend(points.iter().map(|point| u8::from(point.2)));
    for axis in [|point: &Point| point.0, |point: &Point| point.1] {
        let mut last = 0;
        for point in &points {
            put(&mut bytes, &[axis(point) - last]);
            last = axis(point);
        }
    }
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes
}

/// Moves the character after an `A` to the left if it is a `V`.
fn gpos() -> Vec<u8> {
    let glyph = |character: u8| i16::from(character - FIRST) + 1;
    let mut table = vec![];
    // The header, and a list with one lookup that has one table of pairs.
    put(&mut table, &[1, 0, 0, 0, 10]);
    put(&mut table, &[1, 4, 2, 0, 1, 8]);
    // One glyph with a set of one pair that changes the advance.
    put(&mut table, &[1, 12, 4, 0, 1, 18]);
    put(&mut table, &[1, 1, glyph(b'A')]);
    put(&mut table, &[1, glyph(b'V'), -80]);
    table
}

/// Makes a font with the printable ASCII characters. The em square has 1000 units, the ascent is
/// 800, the descent is -200 and the gap between lines is 100. `A` is a triangle, `o` is round, and
/// all others are blocks with different widths. Only the pair `AV` has kerning, of -80 units.
pub fn test_font() -> Vec<u8> {
    let (mut glyf, mut loca, mut hmtx) = (vec![], vec![], vec![]);
    for index in 0..GLYPHS as u8 {
        let character = index.checked_sub(1).map(|index| FIRST + index);
        let advance = 400 + u16::from(index % 5) * 50;
        loca.extend((glyf.len() as u32).to_be_bytes());
        glyf.extend(glyph(&contours(character, advance)));
        put(&mut hmtx, &[advance as i16, 0]);
    }
    loca.extend((glyf.len() as u32).to_be_bytes());

    let mut head = vec![0; 54];
    head[..4].copy_from_slice(&[0, 1, 0, 0]);
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    // The offsets of the glyphs have 32 bits.
    head[51] = 1;

    let mut hhea = vec![];
    put(&mut hhea, &[1, 0, 800, -200, 100]);
    hhea.resize(34, 0);
    put(&mut hhea, &[GLYPHS as i16]);

    let mut maxp = vec![0, 0, 0x50, 0];
    put(&mut maxp, &[GLYPHS as i16]);

    let mut cmap = vec![];
    put(&mut cmap, &[0, 1, 3, 1, 0, 12]);
    // Two ranges of characters: the glyphs, and the end of the list.
    put(&mut cmap, &[4, 32, 0, 4, 4, 1, 0]);
    put(&mut cmap, &[LAST.into(), -1, 0, FIRST.into(), -1]);
    put(&mut cmap, &[1 - i16::from(FIRST), 1, 0, 0]);

    let tables = [
        (*b"GPOS", gpos()),
        (*b"cmap", cmap),
        (*b"glyf", glyf),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
    ];
    let mut font = vec![0, 1, 0, 0];
    put(&mut font, &[tables.len() as i16, 0, 0, 0]);
    let mut offset = font.len() + tables.len() * 16;
    for (tag, table) in &tables {
        font.extend(tag);
        font.extend([0; 4]);
        font.extend((offset as u32).to_be_bytes());
        font.extend((table.len() as u32).to_be_bytes());
        offset += table.len().next_multiple_of(4);
    }
    for (_, table) in tables {
        font.extend(table);
        font.resize(font.len().next_multiple_of(4), 0);
    }
    font
}
