// SPDX-License-Identifier: Zlib
// Copyright (c) 2020 Adubbz, Mikko Mononen memon@inside.org

//! Shapes, and the triangles that fill them with smooth edges.

use alloc::vec::Vec;
use core::ops::Range;

use bytemuck::{Pod, Zeroable};
use libm::{fabsf, sqrtf};

/// The length of the control arms for a quarter of a circle.
const KAPPA90: f32 = 0.552_284_8;
const TESSELLATION_TOLERANCE: f32 = 0.25;
/// Points that are closer are the same.
const DISTANCE_TOLERANCE: f32 = 0.01;
const MITER_LIMIT: f32 = 2.4;
/// The width of the smooth edge in pixels.
pub(crate) const FRINGE_WIDTH: f32 = 1.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub struct Vertex {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
}

impl Vertex {
    pub(crate) const fn new(x: f32, y: f32, u: f32, v: f32) -> Self {
        Self { x, y, u, v }
    }
}

/// The vertices of one closed line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contour {
    /// A triangle fan.
    pub fill: Range<u32>,
    /// A triangle strip around the fan.
    pub fringe: Range<u32>,
}

#[derive(Clone, Copy, Debug)]
enum Command {
    MoveTo([f32; 2]),
    LineTo([f32; 2]),
    BezierTo([f32; 6]),
    /// Turns the closed line around, so that it is a hole.
    Hole,
}

/// One or more closed lines.
#[derive(Clone, Debug, Default)]
pub struct Path(Vec<Command>);

impl Path {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn rect(mut self, x: f32, y: f32, width: f32, height: f32) -> Self {
        self.0.extend([
            Command::MoveTo([x, y]),
            Command::LineTo([x, y + height]),
            Command::LineTo([x + width, y + height]),
            Command::LineTo([x + width, y]),
        ]);
        self
    }

    pub fn rounded_rect(mut self, x: f32, y: f32, width: f32, height: f32, radius: f32) -> Self {
        if radius < 0.1 {
            return self.rect(x, y, width, height);
        }
        let rx = radius.min(fabsf(width) * 0.5) * sign(width);
        let ry = radius.min(fabsf(height) * 0.5) * sign(height);
        let (right, bottom) = (x + width, y + height);
        let arm = 1.0 - KAPPA90;
        self.0.extend([
            Command::MoveTo([x, y + ry]),
            Command::LineTo([x, bottom - ry]),
            Command::BezierTo([x, bottom - ry * arm, x + rx * arm, bottom, x + rx, bottom]),
            Command::LineTo([right - rx, bottom]),
            Command::BezierTo([
                right - rx * arm,
                bottom,
                right,
                bottom - ry * arm,
                right,
                bottom - ry,
            ]),
            Command::LineTo([right, y + ry]),
            Command::BezierTo([right, y + ry * arm, right - rx * arm, y, right - rx, y]),
            Command::LineTo([x + rx, y]),
            Command::BezierTo([x + rx * arm, y, x, y + ry * arm, x, y + ry]),
        ]);
        self
    }

    pub fn ellipse(mut self, cx: f32, cy: f32, rx: f32, ry: f32) -> Self {
        let (kx, ky) = (rx * KAPPA90, ry * KAPPA90);
        self.0.extend([
            Command::MoveTo([cx - rx, cy]),
            Command::BezierTo([cx - rx, cy + ky, cx - kx, cy + ry, cx, cy + ry]),
            Command::BezierTo([cx + kx, cy + ry, cx + rx, cy + ky, cx + rx, cy]),
            Command::BezierTo([cx + rx, cy - ky, cx + kx, cy - ry, cx, cy - ry]),
            Command::BezierTo([cx - kx, cy - ry, cx - rx, cy - ky, cx - rx, cy]),
        ]);
        self
    }

    /// Makes the last shape a hole in the ones before.
    pub fn hole(mut self) -> Self {
        self.0.push(Command::Hole);
        self
    }
}

fn sign(value: f32) -> f32 {
    if value >= 0.0 { 1.0 } else { -1.0 }
}

#[derive(Clone, Copy, Debug, Default)]
struct Point {
    x: f32,
    y: f32,
    /// The direction to the next point.
    dx: f32,
    dy: f32,
    /// The distance to the next point.
    length: f32,
    /// Where the edge moves to when it gets thicker.
    dmx: f32,
    dmy: f32,
    is_corner: bool,
    is_left_turn: bool,
    is_beveled: bool,
    is_inner_bevel: bool,
}

#[derive(Debug, Default)]
struct Line {
    points: Range<usize>,
    is_hole: bool,
    is_convex: bool,
}

/// Turns paths into triangles. It keeps its memory from one path to the next.
#[derive(Debug, Default)]
pub(crate) struct Tessellator {
    points: Vec<Point>,
    lines: Vec<Line>,
}

/// What [`Tessellator::fill`] made.
pub(crate) struct Fill {
    pub is_convex: bool,
    /// Left, top, right and bottom.
    pub bounds: [f32; 4],
}

impl Tessellator {
    pub fn fill(
        &mut self,
        path: &Path,
        vertices: &mut Vec<Vertex>,
        contours: &mut Vec<Contour>,
    ) -> Fill {
        self.flatten(path);
        let bounds = self.measure();
        for line in &mut self.lines {
            line.is_convex = calculate_joins(&mut self.points[line.points.clone()]);
        }
        let is_convex = matches!(self.lines.as_slice(), [line] if line.is_convex);
        contours.extend(
            self.lines
                .iter()
                .map(|line| expand(&self.points[line.points.clone()], is_convex, vertices)),
        );
        Fill { is_convex, bounds }
    }

    fn add_point(&mut self, x: f32, y: f32, is_corner: bool) {
        let start = self.lines.last().map_or(0, |line| line.points.start);
        if let Some(last) = self.points[start..].last_mut()
            && are_equal(last, x, y)
        {
            last.is_corner |= is_corner;
            return;
        }
        self.points.push(Point {
            x,
            y,
            is_corner,
            ..Point::default()
        });
    }

    fn flatten(&mut self, path: &Path) {
        self.points.clear();
        self.lines.clear();
        for command in &path.0 {
            match *command {
                Command::MoveTo([x, y]) => {
                    self.end_line();
                    let start = self.points.len();
                    self.lines.push(Line {
                        points: start..start,
                        ..Line::default()
                    });
                    self.add_point(x, y, true);
                }
                Command::LineTo([x, y]) => self.add_point(x, y, true),
                Command::BezierTo([x2, y2, x3, y3, x4, y4]) => {
                    if let Some(&Point { x, y, .. }) = self.points.last() {
                        self.add_bezier([x, y, x2, y2, x3, y3, x4, y4], 0, true);
                    }
                }
                Command::Hole => {
                    if let Some(line) = self.lines.last_mut() {
                        line.is_hole = true;
                    }
                }
            }
        }
        self.end_line();
    }

    fn end_line(&mut self) {
        if let Some(line) = self.lines.last_mut() {
            line.points.end = self.points.len();
        }
    }

    fn add_bezier(&mut self, curve: [f32; 8], level: u32, is_corner: bool) {
        if level > 10 {
            return;
        }
        let [x1, y1, x2, y2, x3, y3, x4, y4] = curve;
        let dx = x4 - x1;
        let dy = y4 - y1;
        let d2 = fabsf((x2 - x4) * dy - (y2 - y4) * dx);
        let d3 = fabsf((x3 - x4) * dy - (y3 - y4) * dx);
        if (d2 + d3) * (d2 + d3) < TESSELLATION_TOLERANCE * (dx * dx + dy * dy) {
            self.add_point(x4, y4, is_corner);
            return;
        }

        let middle = |a: f32, b: f32| (a + b) * 0.5;
        let (x12, y12) = (middle(x1, x2), middle(y1, y2));
        let (x23, y23) = (middle(x2, x3), middle(y2, y3));
        let (x34, y34) = (middle(x3, x4), middle(y3, y4));
        let (x123, y123) = (middle(x12, x23), middle(y12, y23));
        let (x234, y234) = (middle(x23, x34), middle(y23, y34));
        let (x, y) = (middle(x123, x234), middle(y123, y234));
        self.add_bezier([x1, y1, x12, y12, x123, y123, x, y], level + 1, false);
        self.add_bezier([x, y, x234, y234, x34, y34, x4, y4], level + 1, is_corner);
    }

    /// Calculates the directions between the points, and returns the area that all lines cover.
    fn measure(&mut self) -> [f32; 4] {
        let mut bounds = [1e6f32, 1e6, -1e6, -1e6];
        for line in &mut self.lines {
            let points = &mut self.points[line.points.clone()];
            if let [first, .., last] = points
                && are_equal(last, first.x, first.y)
            {
                line.points.end -= 1;
            }
            let points = &mut self.points[line.points.clone()];
            if points.len() > 2 {
                let area = area(points);
                if (!line.is_hole && area < 0.0) || (line.is_hole && area > 0.0) {
                    points.reverse();
                }
            }
            for index in 0..points.len() {
                let next = points[(index + 1) % points.len()];
                let point = &mut points[index];
                point.dx = next.x - point.x;
                point.dy = next.y - point.y;
                point.length = normalize(&mut point.dx, &mut point.dy);
                bounds = [
                    bounds[0].min(point.x),
                    bounds[1].min(point.y),
                    bounds[2].max(point.x),
                    bounds[3].max(point.y),
                ];
            }
        }
        bounds
    }
}

fn are_equal(point: &Point, x: f32, y: f32) -> bool {
    let (dx, dy) = (x - point.x, y - point.y);
    dx * dx + dy * dy < DISTANCE_TOLERANCE * DISTANCE_TOLERANCE
}

fn normalize(x: &mut f32, y: &mut f32) -> f32 {
    let length = sqrtf(*x * *x + *y * *y);
    if length > 1e-6 {
        let inverse = 1.0 / length;
        *x *= inverse;
        *y *= inverse;
    }
    length
}

fn area(points: &[Point]) -> f32 {
    let first = points[0];
    let triangles = points[1..].windows(2).map(|pair| {
        let (abx, aby) = (pair[0].x - first.x, pair[0].y - first.y);
        let (acx, acy) = (pair[1].x - first.x, pair[1].y - first.y);
        acx * aby - abx * acy
    });
    triangles.fold(0.0, |sum, triangle| sum + triangle) * 0.5
}

/// Calculates how the edge turns at every point. Returns whether the line is convex.
fn calculate_joins(points: &mut [Point]) -> bool {
    let Some(&last) = points.last() else {
        return false;
    };
    let mut previous = last;
    let mut left_turns = 0;
    for point in points.iter_mut() {
        point.dmx = (previous.dy + point.dy) * 0.5;
        point.dmy = (-previous.dx + -point.dx) * 0.5;
        let square = point.dmx * point.dmx + point.dmy * point.dmy;
        if square > 0.000_001 {
            let scale = (1.0 / square).min(600.0);
            point.dmx *= scale;
            point.dmy *= scale;
        }
        point.is_left_turn = point.dx * previous.dy - previous.dx * point.dy > 0.0;
        left_turns += usize::from(point.is_left_turn);

        let limit = (previous.length.min(point.length) * (1.0 / FRINGE_WIDTH)).max(1.01);
        point.is_inner_bevel = square * limit * limit < 1.0;
        point.is_beveled = point.is_corner && square * MITER_LIMIT * MITER_LIMIT < 1.0;
        previous = *point;
    }
    left_turns == points.len()
}

/// Makes the triangles for one line: the area inside, and the edge that fades out.
fn expand(points: &[Point], is_convex: bool, vertices: &mut Vec<Vertex>) -> Contour {
    let half = 0.5 * FRINGE_WIDTH;
    let pairs = || {
        points
            .iter()
            .cycle()
            .skip(points.len().max(1) - 1)
            .zip(points)
    };

    let start = vertices.len() as u32;
    for (previous, point) in pairs() {
        let mut add = |dx: f32, dy: f32| {
            vertices.push(Vertex::new(
                point.x + dx * half,
                point.y + dy * half,
                0.5,
                1.0,
            ));
        };
        if point.is_beveled && !point.is_left_turn {
            add(previous.dy, -previous.dx);
            add(point.dy, -point.dx);
        } else {
            add(point.dmx, point.dmy);
        }
    }
    let middle = vertices.len() as u32;

    // Half of the edge is enough around convex shapes, which need no stencil: it starts at the
    // vertices from above, where the shape is opaque.
    let (left, left_u) = if is_convex {
        (half, 0.5)
    } else {
        (FRINGE_WIDTH + half, 0.0)
    };
    let right = FRINGE_WIDTH - half;
    for (previous, point) in pairs() {
        if point.is_beveled || point.is_inner_bevel {
            bevel_join(previous, point, left, right, left_u, vertices);
        } else {
            let (dx, dy) = (point.dmx, point.dmy);
            vertices.extend([
                Vertex::new(point.x + dx * left, point.y + dy * left, left_u, 1.0),
                Vertex::new(point.x - dx * right, point.y - dy * right, 1.0, 1.0),
            ]);
        }
    }
    if let &[first, second, ..] = &vertices[middle as usize..] {
        vertices.extend([
            Vertex::new(first.x, first.y, left_u, 1.0),
            Vertex::new(second.x, second.y, 1.0, 1.0),
        ]);
    }
    Contour {
        fill: start..middle,
        fringe: middle..vertices.len() as u32,
    }
}

/// The inner side of a corner: one point, or one for each of the lines.
fn choose_bevel(previous: &Point, point: &Point, width: f32) -> [[f32; 2]; 2] {
    if point.is_inner_bevel {
        [
            [point.x + previous.dy * width, point.y - previous.dx * width],
            [point.x + point.dy * width, point.y - point.dx * width],
        ]
    } else {
        [[point.x + point.dmx * width, point.y + point.dmy * width]; 2]
    }
}

fn bevel_join(
    previous: &Point,
    point: &Point,
    left: f32,
    right: f32,
    left_u: f32,
    vertices: &mut Vec<Vertex>,
) {
    const RIGHT_U: f32 = 1.0;
    let (dlx0, dly0) = (previous.dy, -previous.dx);
    let (dlx1, dly1) = (point.dy, -point.dx);
    let at = |[x, y]: [f32; 2], u: f32| Vertex::new(x, y, u, 1.0);
    let center = at([point.x, point.y], 0.5);

    if point.is_left_turn {
        let [inner0, inner1] = choose_bevel(previous, point, left).map(|inner| at(inner, left_u));
        let outer = |x: f32, y: f32| at([point.x - x * right, point.y - y * right], RIGHT_U);
        let (outer0, outer1) = (outer(dlx0, dly0), outer(dlx1, dly1));
        vertices.extend([inner0, outer0]);
        if point.is_beveled {
            vertices.extend([inner0, outer0, inner1, outer1]);
        } else {
            let miter = outer(point.dmx, point.dmy);
            vertices.extend([center, outer0, miter, miter, center, outer1]);
        }
        vertices.extend([inner1, outer1]);
    } else {
        let [inner0, inner1] =
            choose_bevel(previous, point, -right).map(|inner| at(inner, RIGHT_U));
        let outer = |x: f32, y: f32| at([point.x + x * left, point.y + y * left], left_u);
        let (outer0, outer1) = (outer(dlx0, dly0), outer(dlx1, dly1));
        vertices.extend([outer0, inner0]);
        if point.is_beveled {
            vertices.extend([outer0, inner0, outer1, inner1]);
        } else {
            let miter = outer(point.dmx, point.dmy);
            vertices.extend([outer0, center, miter, miter, outer1, center]);
        }
        vertices.extend([outer1, inner1]);
    }
}
