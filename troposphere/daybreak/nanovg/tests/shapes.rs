// SPDX-License-Identifier: Zlib
// Copyright (c) 2020 Adubbz, Mikko Mononen memon@inside.org

//! Shapes, colors and the scissor, as triangles and as pictures.

use ams_nanovg::{Canvas, Color, Font, Frame, Paint, Path, Picture, Scissor, Shape, Vertex};

const BLACK: [u8; 4] = [0, 0, 0, 255];
const WHITE: Color = Color::rgb(255, 255, 255);

fn frame(draw: impl FnOnce(&mut Canvas)) -> Frame {
    let font = ams_truetype::test_font();
    let mut canvas = Canvas::new(Font::parse(&font).unwrap());
    canvas.begin_frame();
    draw(&mut canvas);
    canvas.end_frame().clone()
}

/// Draws on a black picture of 40 by 40 pixels, and returns the red part.
fn picture(draw: impl FnOnce(&mut Canvas)) -> impl Fn(usize, usize) -> u8 {
    let mut picture = Picture::new(40, 40);
    picture.draw(&frame(draw));
    move |x, y| picture.pixel(x, y)[0]
}

#[test]
fn a_rectangle_is_a_fan_with_a_soft_edge() {
    let frame = frame(|canvas| canvas.fill(&Path::new().rect(10.0, 20.0, 100.0, 50.0), WHITE));
    let vertex = |[x, y]: [f32; 2], u| Vertex { x, y, u, v: 1.0 };
    let inner = [[10.5, 20.5], [10.5, 69.5], [109.5, 69.5], [109.5, 20.5]];
    let outer = [[9.5, 19.5], [9.5, 70.5], [110.5, 70.5], [110.5, 19.5]];
    let fan = inner.map(|at| vertex(at, 0.5));
    let strip =
        [0, 1, 2, 3, 0].map(|corner| [vertex(inner[corner], 0.5), vertex(outer[corner], 1.0)]);
    assert_eq!(frame.vertices, [&fan, strip.as_flattened()].concat());
    assert_eq!(frame.calls.len(), 1);
    assert_eq!(frame.calls[0].shape, Shape::ConvexFill { contours: 0..1 });
    assert_eq!(
        (&frame.contours[0].fill, &frame.contours[0].fringe),
        (&(0..4), &(4..14))
    );
}

#[test]
fn whole_pixels_have_sharp_edges() {
    let pixel = picture(|canvas| canvas.fill(&Path::new().rect(10.0, 10.0, 10.0, 5.0), WHITE));
    for (x, y, expected) in [
        (9, 12, 0),
        (10, 12, 255),
        (19, 12, 255),
        (20, 12, 0),
        (15, 9, 0),
        (15, 10, 255),
        (15, 14, 255),
        (15, 15, 0),
    ] {
        assert_eq!(pixel(x, y), expected, "{x}, {y}");
    }
}

#[test]
fn an_edge_inside_of_a_pixel_covers_a_part_of_it() {
    let pixel = picture(|canvas| canvas.fill(&Path::new().rect(10.25, 10.0, 10.0, 10.0), WHITE));
    assert_eq!(
        [9, 10, 19, 20, 21].map(|x| pixel(x, 15)),
        [0, 191, 255, 64, 0]
    );
}

#[test]
fn rounded_corners_are_open() {
    let pixel = picture(|canvas| {
        canvas.fill(&Path::new().rounded_rect(0.0, 0.0, 40.0, 40.0, 10.0), WHITE);
    });
    for [x, y] in [[0, 0], [39, 0], [0, 39], [39, 39]] {
        assert_eq!(pixel(x, y), 0);
    }
    // The arc goes through (2.93, 2.93).
    assert!((1..255).contains(&pixel(2, 3)));
    assert_eq!((pixel(1, 2), pixel(4, 4)), (0, 255));
    assert_eq!(
        (pixel(0, 20), pixel(20, 0), pixel(39, 20), pixel(20, 39)),
        (255, 255, 255, 255)
    );

    // A large radius ends in the middle of the sides, and a tiny one makes no difference.
    let circle =
        frame(|canvas| canvas.fill(&Path::new().rounded_rect(0.0, 0.0, 20.0, 20.0, 99.0), WHITE));
    let half =
        frame(|canvas| canvas.fill(&Path::new().rounded_rect(0.0, 0.0, 20.0, 20.0, 10.0), WHITE));
    assert_eq!(circle.vertices, half.vertices);
    let sharp =
        frame(|canvas| canvas.fill(&Path::new().rounded_rect(0.0, 0.0, 20.0, 20.0, 0.05), WHITE));
    let rect = frame(|canvas| canvas.fill(&Path::new().rect(0.0, 0.0, 20.0, 20.0), WHITE));
    assert_eq!(sharp.vertices, rect.vertices);
}

#[test]
fn an_ellipse_has_the_right_size() {
    let pixel = picture(|canvas| canvas.fill(&Path::new().ellipse(20.0, 20.0, 15.0, 5.0), WHITE));
    let columns = (0..40).filter(|&x| pixel(x, 20) > 127).count();
    let rows = (0..40).filter(|&y| pixel(20, y) > 127).count();
    assert_eq!((columns, rows), (30, 10));
    let area: u32 = (0..1600).map(|at| u32::from(pixel(at % 40, at / 40))).sum();
    // The curves turn into lines that are up to a quarter of a pixel inside.
    let expected = std::f32::consts::PI * 15.0 * 5.0;
    let missing = expected - area as f32 / 255.0;
    assert!((0.0..expected * 0.04).contains(&missing), "{missing}");
}

#[test]
fn shapes_that_overlap_are_one_shape() {
    let color = Color::rgba(255, 255, 255, 128);
    let cross = Path::new()
        .ellipse(20.0, 20.0, 4.0, 12.0)
        .ellipse(20.0, 20.0, 12.0, 4.0);
    let mut frame = frame(|canvas| canvas.fill(&cross, color));
    assert!(matches!(&frame.calls[0].shape, Shape::Fill { contours, .. } if *contours == (0..2)));
    let mut picture = Picture::new(40, 40);
    picture.draw(&frame);
    for [x, y] in [[20, 20], [20, 10], [10, 20]] {
        assert_eq!(picture.pixel(x, y)[0], 128);
    }
    assert_eq!(picture.pixel(12, 12), BLACK);

    // The stencil buffer is empty again.
    let first = picture.clone();
    frame.textures.clear();
    let mut twice = Picture::new(40, 40);
    twice.draw(&frame);
    twice.draw(&frame);
    assert!(
        first
            .pixels()
            .iter()
            .zip(twice.pixels())
            .all(|(once, twice)| {
                let expected = f32::from(once[0]) * (2.0 - f32::from(once[0]) / 255.0);
                (expected - f32::from(twice[0])).abs() <= 2.0
            })
    );
}

#[test]
fn a_hole_stays_empty() {
    let path = Path::new()
        .rect(5.0, 5.0, 30.0, 30.0)
        .rounded_rect(10.0, 10.0, 20.0, 20.0, 5.0)
        .hole();
    let pixel = picture(|canvas| canvas.fill(&path, WHITE));
    assert_eq!(
        [4, 5, 9, 10, 29, 30, 34, 35].map(|x| pixel(x, 20)),
        [0, 255, 255, 0, 0, 255, 255, 0]
    );
    // Behind the round corner.
    assert_eq!(pixel(10, 10), 255);
}

#[test]
fn a_linear_gradient_goes_from_its_start_to_its_end() {
    let paint = Paint::linear_gradient([10.0, 0.0], [30.0, 0.0], Color::rgb(0, 0, 0), WHITE);
    let pixel = picture(|canvas| canvas.fill(&Path::new().rect(0.0, 0.0, 40.0, 40.0), paint));
    for (x, expected) in [(5, 0), (10, 6), (19, 121), (20, 134), (29, 249), (35, 255)] {
        assert!(
            pixel(x, 20).abs_diff(expected) <= 1,
            "{x}: {}",
            pixel(x, 20)
        );
        assert_eq!(pixel(x, 20), pixel(x, 0));
    }

    // Without a direction, it goes down over one pixel.
    let paint = Paint::linear_gradient([20.0; 2], [20.0; 2], Color::rgb(0, 0, 0), WHITE);
    let pixel = picture(|canvas| canvas.fill(&Path::new().rect(0.0, 0.0, 40.0, 40.0), paint));
    assert_eq!((pixel(20, 18), pixel(20, 21)), (0, 255));
}

#[test]
fn a_box_gradient_fades_around_its_edge() {
    let paint = Paint::box_gradient(
        [10.0, 10.0, 20.0, 20.0],
        0.0,
        10.0,
        WHITE,
        Color::rgba(255, 255, 255, 0),
    );
    let pixel = picture(|canvas| canvas.fill(&Path::new().rect(0.0, 0.0, 40.0, 40.0), paint));
    // Half of it is left at the edge, and it ends 5 pixels before and after.
    for (x, expected) in [
        (4, 0),
        (5, 13),
        (9, 115),
        (10, 140),
        (14, 242),
        (15, 255),
        (20, 255),
    ] {
        assert!(
            pixel(x, 20).abs_diff(expected) <= 1,
            "{x}: {}",
            pixel(x, 20)
        );
        assert_eq!(pixel(39 - x, 20), pixel(x, 20));
        assert_eq!(pixel(20, x), pixel(x, 20));
    }
}

#[test]
fn the_scissor_limits_shapes_until_it_is_removed() {
    let everything = Path::new().rect(0.0, 0.0, 40.0, 40.0);
    let pixel = picture(|canvas| {
        canvas.set_scissor(Some(Scissor([10.0, 20.0, 5.0, 10.0])));
        canvas.fill(&everything, WHITE);
    });
    assert_eq!([9, 10, 14, 15].map(|x| pixel(x, 25)), [0, 255, 255, 0]);
    assert_eq!([19, 20, 29, 30].map(|y| pixel(12, y)), [0, 255, 255, 0]);

    let pixel = picture(|canvas| {
        canvas.set_scissor(Some(Scissor([10.0, 20.0, -5.0, 10.0])));
        canvas.fill(&everything, WHITE);
    });
    assert_eq!(pixel(12, 25), 0);

    let pixel = picture(|canvas| {
        canvas.set_scissor(Some(Scissor([10.0, 20.0, 5.0, 10.0])));
        canvas.set_scissor(None);
        canvas.fill(&everything, WHITE);
    });
    assert_eq!((pixel(0, 0), pixel(39, 39)), (255, 255));
}
