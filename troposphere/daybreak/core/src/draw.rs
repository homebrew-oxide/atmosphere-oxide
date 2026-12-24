// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

//! What the menus are made of. Areas are left, top, width and height.

use alloc::format;
use core::time::Duration;

use libm::cos;
use nanovg::{Color, Context as Canvas, Paint, VerticalAlign, Winding};

/// The name of the font for all texts.
#[doc(alias = "SwitchStandardFont")]
pub const FONT: &str = "switch-standard";

const WINDOW_CORNER_RADIUS: f32 = 20.0;
const TEXT_AREA_CORNER_RADIUS: f32 = 10.0;
const BUTTON_CORNER_RADIUS: f32 = 3.0;

const BLACK: Color = Color::rgb(0, 0, 0);
const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);
/// Where the gradient of selected buttons and of the progress bar starts.
const ACCENT: Color = Color::rgb(83, 71, 185);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ButtonStyle {
    Standard,
    Selected,
    Disabled,
    File,
    FileSelected,
}

/// The end of the gradient of a selected button, which gets lighter and darker.
fn selection_color(time: Duration) -> Color {
    let seconds = time.as_nanos() as f64 / 1_000_000_000.0;
    let brightness = (-0.5 * cos(3.0 * seconds) + 0.5) as f32;
    let mix = |dark: u8, light: u8| {
        let range = f32::from(light - dark);
        (f32::from(dark) + range * (brightness * 0.7 + 0.3)) as u8
    };
    Color::rgb(mix(83, 128), mix(71, 126), mix(185, 230))
}

fn star(canvas: &mut Canvas<'_>, x: f32, y: f32, width: f32) {
    canvas.begin_path();
    canvas.ellipse(x, y, width, width * 3.0);
    canvas.ellipse(x, y, width * 3.0, width);
    canvas.fill_color(Color::rgb(65, 71, 115));
    canvas.fill();
}

/// The night sky behind all windows.
pub(crate) fn background(canvas: &mut Canvas<'_>, width: f32, height: f32) {
    let center = width / 2.0;
    let paint = Paint::linear_gradient(
        [center, 0.0],
        [center, height + 20.0],
        Color::rgb(20, 24, 50),
        Color::rgb(46, 57, 127),
    );
    canvas.begin_path();
    canvas.rect(0.0, 0.0, width, height);
    canvas.fill_paint(paint);
    canvas.fill();

    for [x, y, size] in [
        [40.0, 64.0, 3.0],
        [110.0, 300.0, 3.0],
        [200.0, 150.0, 4.0],
        [370.0, 280.0, 3.0],
        [450.0, 40.0, 3.5],
        [710.0, 90.0, 3.0],
        [900.0, 240.0, 3.0],
        [970.0, 64.0, 4.0],
        [1160.0, 160.0, 3.5],
        [1210.0, 350.0, 3.0],
    ] {
        star(canvas, x, y, size);
    }
}

/// Draws around a rounded rectangle, but not on it.
fn shadow(canvas: &mut Canvas<'_>, area: [f32; 4], corner_radius: f32, paint: Paint) {
    let [x, y, width, height] = area;
    canvas.begin_path();
    canvas.rect(x - 10.0, y - 10.0, width + 20.0, height + 30.0);
    canvas.rounded_rect(x, y, width, height, corner_radius);
    canvas.path_winding(Winding::HOLE);
    canvas.fill_paint(paint);
    canvas.fill();
}

pub(crate) fn window(canvas: &mut Canvas<'_>, title: &str, area: [f32; 4]) {
    let [x, y, width, height] = area;
    let center = x + width / 2.0;
    let paint = Paint::linear_gradient(
        [center, y],
        [center, y + height + height / 4.0],
        Color::rgb(255, 255, 255),
        Color::rgb(188, 214, 234),
    );
    canvas.begin_path();
    canvas.rounded_rect(x, y, width, height, WINDOW_CORNER_RADIUS);
    canvas.fill_paint(paint);
    canvas.fill();

    let paint = Paint::box_gradient(
        [x, y + 2.0, width, height],
        WINDOW_CORNER_RADIUS * 2.0,
        10.0,
        Color::rgba(0, 0, 0, 128),
        TRANSPARENT,
    );
    shadow(canvas, area, WINDOW_CORNER_RADIUS, paint);

    // Long titles get smaller.
    let size = (47.0 - title.len() as f32 * 0.5).min(32.0);
    set_font(canvas, size, VerticalAlign::Middle, BLACK);
    centered_text(canvas, x, y + 40.0, width, title);
}

fn set_font(canvas: &mut Canvas<'_>, size: f32, align: VerticalAlign, color: Color) {
    canvas.font_face(FONT);
    canvas.font_size(size);
    canvas.text_align(align);
    canvas.fill_color(color);
}

fn centered_text(canvas: &mut Canvas<'_>, x: f32, y: f32, width: f32, text: &str) {
    let text_width = canvas.text_bounds(0.0, 0.0, text).advance;
    canvas.text(x + width * 0.5 - text_width * 0.5, y, text);
}

pub(crate) fn button(
    canvas: &mut Canvas<'_>,
    text: &str,
    area: [f32; 4],
    style: ButtonStyle,
    time: Duration,
) {
    let [x, y, width, height] = area;
    let is_selected = matches!(style, ButtonStyle::Selected | ButtonStyle::FileSelected);
    if is_selected {
        let middle = y + height / 2.0;
        let paint = Paint::linear_gradient(
            [x, middle],
            [x + width, middle],
            ACCENT,
            selection_color(time),
        );
        canvas.begin_path();
        canvas.rounded_rect(x, y, width, height, BUTTON_CORNER_RADIUS);
        canvas.fill_paint(paint);
        canvas.fill();
    }

    if style != ButtonStyle::File {
        let alpha = if style == ButtonStyle::Standard {
            128
        } else {
            64
        };
        let inner = Color::rgba(0, 0, 0, alpha);
        let paint = Paint::box_gradient(area, BUTTON_CORNER_RADIUS, 5.0, inner, TRANSPARENT);
        shadow(canvas, area, BUTTON_CORNER_RADIUS, paint);
    }

    let color = match style {
        ButtonStyle::Selected | ButtonStyle::FileSelected => Color::rgb(255, 255, 255),
        ButtonStyle::Disabled => Color::rgba(0, 0, 0, 64),
        ButtonStyle::Standard | ButtonStyle::File => BLACK,
    };
    set_font(canvas, 20.0, VerticalAlign::Middle, color);
    let middle = y + height * 0.5;
    if matches!(style, ButtonStyle::File | ButtonStyle::FileSelected) {
        canvas.text(x + 10.0, middle, text);
    } else {
        centered_text(canvas, x, middle, width, text);
    }
}

pub(crate) fn text_background(canvas: &mut Canvas<'_>, area: [f32; 4]) {
    let [x, y, width, height] = area;
    canvas.begin_path();
    canvas.rounded_rect(x, y, width, height, TEXT_AREA_CORNER_RADIUS);
    canvas.fill_color(Color::rgba(0, 0, 0, 16));
    canvas.fill();
}

/// Draws one line in the middle between `x` and `x + width`.
pub(crate) fn text(canvas: &mut Canvas<'_>, x: f32, y: f32, width: f32, text: &str) {
    set_font(canvas, 20.0, VerticalAlign::Top, BLACK);
    centered_text(canvas, x, y, width, text);
}

/// `progress` goes from 0 to 1.
pub(crate) fn progress_text(canvas: &mut Canvas<'_>, x: f32, y: f32, progress: f32) {
    set_font(canvas, 24.0, VerticalAlign::Middle, BLACK);
    let text = format!("{}% complete", (progress * 100.0) as i32);
    canvas.text(x, y, &text);
}

pub(crate) fn progress_bar(canvas: &mut Canvas<'_>, area: [f32; 4], progress: f32) {
    let [x, y, width, height] = area;
    canvas.begin_path();
    canvas.rounded_rect(x, y, width, height, WINDOW_CORNER_RADIUS);
    canvas.fill_color(Color::rgba(0, 0, 0, 128));
    canvas.fill();

    if progress > 0.0 {
        let middle = y + 0.5 * height;
        let paint = Paint::linear_gradient(
            [x, middle],
            [x + width, middle],
            ACCENT,
            Color::rgb(128, 126, 230),
        );
        let filled = WINDOW_CORNER_RADIUS + (width - WINDOW_CORNER_RADIUS) * progress;
        canvas.begin_path();
        canvas.rounded_rect(x, y, filled, height, WINDOW_CORNER_RADIUS);
        canvas.fill_paint(paint);
        canvas.fill();
    }
}

/// Draws lines of text. When they do not fit, only the last ones are visible.
pub(crate) fn text_block(canvas: &mut Canvas<'_>, text: &str, area: [f32; 4]) {
    let [x, y, width, height] = area;
    canvas.save();
    canvas.scissor(x, y, width, height);
    set_font(canvas, 18.0, VerticalAlign::Top, BLACK);
    canvas.text_line_height(1.3);
    let [_, _, _, bottom] = canvas.text_box_bounds(0.0, 0.0, width, text);
    let hidden = if bottom > height {
        bottom - height
    } else {
        0.0
    };
    canvas.text_box(x, y - hidden, width, text);
    canvas.restore();
}
