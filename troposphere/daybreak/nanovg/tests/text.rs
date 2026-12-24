// SPDX-License-Identifier: Zlib
// Copyright (c) 2009-2013 Mikko Mononen memon@inside.org

//! Where text goes, how it breaks into lines, and the textures with its glyphs.
//!
//! The em square of the font has 1000 units, so a unit is a hundredth of a pixel at the size of 10.
//! A line has an ascent of 900 units with the gap, and a descent of 200.

use std::ops::Range;
use std::sync::LazyLock;

use ams_nanovg::{
    Canvas, Color, Font, Frame, MAX_TEXTURES, Path, Picture, Scissor, TextStyle, TextureUpdate,
    VerticalAlign,
};

static FONT: LazyLock<Vec<u8>> = LazyLock::new(ams_truetype::test_font);

fn canvas() -> Canvas<'static> {
    let mut canvas = Canvas::new(Font::parse(&FONT).unwrap());
    canvas.begin_frame();
    canvas
}

fn style(size: f32) -> TextStyle {
    TextStyle {
        size,
        align: VerticalAlign::Top,
        color: Color::rgb(255, 255, 255),
    }
}

/// Left, top, right and bottom of all glyphs.
fn quads(frame: &Frame) -> Vec<[f32; 4]> {
    let glyphs = frame.vertices.as_chunks::<6>().0;
    glyphs
        .iter()
        .map(|glyph| [glyph[0].x, glyph[0].y, glyph[1].x, glyph[1].y])
        .collect()
}

/// The sizes of the new textures.
fn created(frame: &Frame) -> Vec<[u32; 2]> {
    let updates = frame.textures.iter();
    updates
        .filter_map(|update| match *update {
            TextureUpdate::Create { width, height, .. } => Some([width, height]),
            TextureUpdate::Write { .. } => None,
        })
        .collect()
}

/// The number of glyphs in each line of a text box, by their distance from the first one.
fn lines(width: f32, text: &str) -> Vec<usize> {
    let mut canvas = canvas();
    canvas.text_box(0.0, 0.0, width, 2.0, &style(10.0), text);
    let quads = quads(canvas.end_frame());
    // Lines are 11 pixels high, so with a line height of 2 they are 22 pixels apart.
    let mut lines = vec![];
    for [_, _, _, bottom] in quads {
        let line = (bottom / 22.0) as usize;
        lines.resize(lines.len().max(line + 1), 0);
        lines[line] += 1;
    }
    lines
}

#[test]
fn a_text_is_as_wide_as_its_glyphs() {
    let mut canvas = canvas();
    let font = Font::parse(&FONT).unwrap();
    let advance = |character| i32::from(font.advance(font.glyph_index(character)));
    // Every glyph moves the pen by whole pixels.
    let expected: i32 = "Daybreak"
        .chars()
        .map(|c| (advance(c) * 2 + 50) / 100)
        .sum();
    assert_eq!(canvas.text_width(20.0, "Daybreak"), expected as f32);
    assert_eq!(canvas.text_width(20.0, ""), 0.0);

    let pair = canvas.text_width(20.0, "A") + canvas.text_width(20.0, "V");
    assert_eq!(canvas.text_width(20.0, "VA"), pair);
    // The kerning of -1.6 pixels is rounded to -1.
    assert_eq!(canvas.text_width(20.0, "AV"), pair - 1.0);
    // Measuring needs no texture.
    let frame = canvas.end_frame();
    assert!(frame.vertices.is_empty() && frame.calls.is_empty());
}

#[test]
fn text_starts_at_its_top_or_goes_through_its_middle() {
    let draw = |align| {
        let mut canvas = canvas();
        canvas.text(
            100.0,
            50.0,
            &TextStyle {
                align,
                ..style(20.0)
            },
            "AA",
        );
        quads(canvas.end_frame())
    };
    let top = draw(VerticalAlign::Top);
    let middle = draw(VerticalAlign::Middle);
    assert_eq!(top.len(), 2);
    // The baseline is 900 / 1100 of the size below the top, and 350 / 1100 below the middle.
    assert_eq!(top[0][3], (50.0_f32 + 16.363).floor() + 1.0);
    assert_eq!(middle[0][3], (50.0_f32 + 6.363).floor() + 1.0);
    let width = canvas().text_width(20.0, "A");
    assert_eq!(top[1][0] - top[0][0], width);
    assert!((99.0..=101.0).contains(&top[0][0]));
}

#[test]
fn lines_end_between_words() {
    let word = canvas().text_width(10.0, "ooo");
    let space = canvas().text_width(10.0, " ");
    assert_eq!(lines(1000.0, "ooo ooo ooo"), [11]);
    assert_eq!(lines(word * 2.0 + space, "ooo ooo ooo"), [7, 3]);
    assert_eq!(lines(word * 2.0 + space - 1.0, "ooo ooo ooo"), [3, 3, 3]);
    // A word that is too long breaks anywhere.
    assert_eq!(lines(word, "ooooooo"), [3, 3, 1]);
    assert_eq!(lines(1000.0, "ooo\nooo\n\nooo"), [3, 3, 0, 3]);
    // Spaces at the start of a line have no glyphs.
    assert_eq!(lines(1000.0, "  ooo\n oo"), [3, 2]);
    assert!(lines(1000.0, "").is_empty());
}

#[test]
fn the_height_of_a_text_box_ends_with_the_last_line() {
    let mut canvas = canvas();
    let mut height = |text| canvas.text_box_height(1000.0, 1.5, 10.0, text);
    let is_close = |value: f32, expected: f32| (value - expected).abs() < 0.001;
    // One line is as high as the size of the font.
    assert_eq!(height(""), 0.0);
    assert!(is_close(height("o"), 10.0));
    assert!(is_close(height("o\no\no"), 40.0));
    assert!(is_close(height("o\no\no\n"), 40.0));
}

#[test]
fn glyphs_have_the_color_and_the_scissor_of_the_text() {
    let mut canvas = canvas();
    canvas.set_scissor(Some(Scissor([0.0, 0.0, 64.0, 25.0])));
    let color = Color::rgb(200, 100, 0);
    // The second character is a block.
    canvas.text(
        0.0,
        0.0,
        &TextStyle {
            color,
            ..style(40.0)
        },
        "oI",
    );
    let frame = canvas.end_frame();
    let [_, [left, top, right, bottom]] = quads(frame)[..] else {
        panic!("there are two glyphs");
    };
    assert!(top < 20.0 && bottom > 30.0);
    let mut picture = Picture::new(64, 64);
    picture.draw(frame);
    let x = ((left + right) / 2.0) as usize;
    assert_eq!(picture.pixel(x, 24), [200, 100, 0, 255]);
    assert_eq!(picture.pixel(x, 25), [0, 0, 0, 255]);
}

#[test]
fn a_glyph_is_only_drawn_into_the_texture_once() {
    let mut canvas = canvas();
    canvas.text(0.0, 0.0, &style(20.0), "ooo");
    let frame = canvas.end_frame();
    let [
        TextureUpdate::Create { width, height, .. },
        TextureUpdate::Write { rows, pixels, .. },
    ] = &frame.textures[..]
    else {
        panic!("there is one new texture with glyphs");
    };
    assert_eq!((*width, *height), (512, 512));
    assert_eq!(pixels.len(), 512 * rows.len());

    canvas.begin_frame();
    canvas.text(5.0, 5.0, &style(20.0), "o");
    assert!(canvas.end_frame().textures.is_empty());
    canvas.begin_frame();
    canvas.text(5.0, 5.0, &style(20.0), "x");
    assert!(matches!(
        canvas.end_frame().textures[..],
        [TextureUpdate::Write { .. }]
    ));
}

#[test]
fn a_full_texture_makes_room_in_a_new_one() {
    const SIZES: Range<u32> = 60..80;
    let draw = |canvas: &mut Canvas, size: u32| {
        canvas.text(0.0, size as f32 * 5.0, &style(size as f32), "BCDEFGHoAV");
    };
    // With an own canvas for each line, the first texture is large enough.
    let mut expected = Picture::new(600, 480);
    for size in SIZES {
        let mut canvas = canvas();
        draw(&mut canvas, size);
        expected.draw(canvas.end_frame());
    }

    let mut canvas = Canvas::new(Font::parse(&FONT).unwrap());
    let mut picture = Picture::new(600, 480);
    let mut sizes = vec![];
    for _ in 0..3 {
        canvas.begin_frame();
        // Hides the last frame.
        canvas.fill(
            &Path::new().rect(0.0, 0.0, 600.0, 480.0),
            Color::rgb(0, 0, 0),
        );
        for size in SIZES {
            draw(&mut canvas, size);
        }
        let frame = canvas.end_frame();
        picture.draw(frame);
        assert!(picture.pixels() == expected.pixels());
        sizes.push(created(frame));
    }
    // The larger texture has room for all glyphs, and stays.
    assert_eq!(sizes, [vec![[512, 512], [1024, 512]], vec![], vec![]]);
}

#[test]
fn there_are_never_too_many_textures() {
    let mut canvas = Canvas::new(Font::parse(&FONT).unwrap());
    let mut picture = Picture::new(1, 1);
    let mut draw = |text: &str| {
        canvas.begin_frame();
        for size in 300..360 {
            canvas.text(0.0, 0.0, &style(size as f32), text);
        }
        let frame = canvas.end_frame();
        picture.draw(frame);
        created(frame)
    };
    let text = "BCDEFGHIJKLMNOPQRSTUVWXYZ";
    let first = draw(text);
    assert_eq!(first, [[512, 512], [1024, 512], [1024, 1024], [2048, 1024]]);
    assert_eq!(first.len(), MAX_TEXTURES);
    for _ in 0..3 {
        assert!(draw(text).len() < MAX_TEXTURES);
    }
}
