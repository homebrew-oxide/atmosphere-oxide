// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

//! Pictures of the menus. The areas follow from the constants of the original menus: left, top,
//! width and height.

mod common;

use ams_nanovg::Picture;
use common::{App, Console};
use nx_services::hid::NpadButton;

type Area = [usize; 4];
type Pixel = [u8; 4];

/// Compares the pixels on both sides of the middle of each edge.
#[track_caller]
fn assert_area(picture: &Picture, area: Area, is_edge: impl Fn(Pixel, Pixel) -> bool) {
    let [x, y, width, height] = area;
    let (right, bottom) = (x + width, y + height);
    let (column, row) = (x + width / 2, y + height / 2);
    for [inside, outside] in [
        [(x, row), (x - 1, row)],
        [(right - 1, row), (right, row)],
        [(column, y), (column, y - 1)],
        [(column, bottom - 1), (column, bottom)],
    ] {
        let [inner, outer] = [inside, outside].map(|(x, y)| picture.pixel(x, y));
        assert!(
            is_edge(inner, outer),
            "{area:?} has no edge between {inside:?} and {outside:?}: {inner:?}, {outer:?}",
        );
    }
}

/// White on the night sky.
#[track_caller]
fn assert_window(picture: &Picture, area: Area) {
    assert_area(picture, area, |inner, outer| {
        inner[0] > 190 && outer[0] < 60
    });
}

/// Has a shadow around it, but the color of the window.
#[track_caller]
fn assert_button(picture: &Picture, area: Area) {
    assert_area(picture, area, |inner, outer| {
        inner[0] > 190 && inner[0] - 5 > outer[0]
    });
}

/// Is blue.
#[track_caller]
fn assert_selected(picture: &Picture, area: Area) {
    let is_blue = |pixel: Pixel| pixel[2] > 180 && pixel[2].saturating_sub(pixel[0]) > 90;
    assert_area(picture, area, |inner, outer| {
        is_blue(inner) && !is_blue(outer)
    });
}

/// Is a little darker than the window.
#[track_caller]
fn assert_text_area(picture: &Picture, area: Area) {
    assert_area(picture, area, |inner, outer| {
        (10..20).contains(&(i32::from(outer[0]) - i32::from(inner[0])))
    });
}

const LEFT_BUTTON: usize = 360;
const RIGHT_BUTTON: usize = 640;

#[test]
fn the_background_is_a_gradient_with_stars() {
    let picture = App::start(&Console::new()).picture();
    assert_eq!(picture.pixel(640, 0), [20, 24, 50, 255]);
    assert_eq!(picture.pixel(640, 719), [45, 56, 125, 255]);
    for (x, y) in [(40, 64), (200, 150), (1210, 350)] {
        assert_eq!(picture.pixel(x, y), [65, 71, 115, 255]);
    }
}

#[test]
fn main_menu() {
    let picture = App::start(&Console::new()).picture();
    assert_window(&picture, [440, 240, 400, 240]);
    assert_selected(&picture, [460, 330, 360, 60]);
    assert_button(&picture, [460, 400, 360, 60]);
}

#[test]
fn error() {
    let console = Console::new();
    console.state.borrow_mut().is_nso = true;
    let without_result = App::start(&console).picture();
    assert_window(&without_result, [340, 253, 600, 214]);
    assert_selected(&without_result, [360, 387, 560, 60]);

    console.state.borrow_mut().config.insert(65000, Err(0x2E8));
    let with_result = App::start(&console).picture();
    assert_window(&with_result, [340, 241, 600, 238]);
    assert_selected(&with_result, [360, 399, 560, 60]);
}

#[test]
fn file_list() {
    let mut app = App::start(&Console::new());
    app.press(NpadButton::A);
    let first = app.picture();
    assert_window(&first, [40, 20, 1200, 680]);
    assert_text_area(&first, [60, 110, 1160, 560]);
    assert_selected(&first, [70, 120, 1140, 40]);
    app.press(NpadButton::DOWN);
    assert_selected(&app.picture(), [70, 170, 1140, 40]);
}

#[test]
fn from_the_validation_to_the_installation() {
    let console = Console::new();
    let mut app = App::start_with(&console, Some("/update/"));
    let validating = app.picture();
    assert_window(&validating, [340, 60, 600, 600]);
    assert_text_area(&validating, [360, 150, 560, 410]);
    app.wait();
    let valid = app.picture();
    assert_button(&valid, [LEFT_BUTTON, 580, 270, 60]);
    assert_selected(&valid, [RIGHT_BUTTON, 580, 270, 60]);

    app.press(NpadButton::A);
    let settings = app.picture();
    assert_window(&settings, [340, 275, 600, 170]);
    assert_button(&settings, [LEFT_BUTTON, 365, 270, 60]);
    assert_selected(&settings, [RIGHT_BUTTON, 365, 270, 60]);

    app.press(NpadButton::A);
    let variant = app.picture();
    assert_window(&variant, [340, 275, 600, 170]);
    assert_selected(&variant, [LEFT_BUTTON, 365, 270, 60]);
    assert_button(&variant, [RIGHT_BUTTON, 365, 270, 60]);

    app.press(NpadButton::A);
    let warning = app.picture();
    assert_window(&warning, [340, 253, 600, 214]);
    assert_button(&warning, [LEFT_BUTTON, 387, 270, 60]);
    assert_selected(&warning, [RIGHT_BUTTON, 387, 270, 60]);

    app.press(NpadButton::A);
    let start = app.picture();
    assert_window(&start, [340, 60, 600, 600]);
    assert_area(&start, [360, 200, 560, 30], |inner, outer| {
        inner[0] < 130 && outer[0] > 200
    });
    assert_text_area(&start, [360, 240, 560, 320]);

    app.wait();
    app.wait();
    console.state.borrow_mut().progress = [1, 2];
    app.wait();
    // The filled part is 20 pixels wide at the beginning, and the rest grows with the progress.
    assert_selected(&app.picture(), [360, 200, 20 + 540 / 2, 30]);

    console.state.borrow_mut().wait = 0;
    console.state.borrow_mut().is_prepared = true;
    app.wait();
    app.wait();
    let finished = app.picture();
    assert_button(&finished, [LEFT_BUTTON, 580, 270, 60]);
    assert_selected(&finished, [RIGHT_BUTTON, 580, 270, 60]);
}
