// SPDX-License-Identifier: MIT
// Copyright (c) 2017 Sean Barrett

//! Fills outlines. The value of a pixel is the area that the glyph covers in it.

use alloc::vec;
use alloc::vec::Vec;

use libm::{ceilf, fabsf, floorf};
use ttf_parser::OutlineBuilder;

use crate::PixelBox;

/// How far a line may be away from the curve it stands for, in pixels.
const FLATNESS: f32 = 0.35;

/// Turns the outline of a glyph into lines. The points are in units of the font.
pub(crate) struct Outline {
    scale: f32,
    origin: [f32; 2],
    /// The square of the largest distance between a line and its curve.
    tolerance: f32,
    start: [f32; 2],
    last: [f32; 2],
    coverage: Coverage,
}

impl Outline {
    pub(crate) fn new(scale: f32, area: PixelBox) -> Self {
        Self {
            scale,
            origin: [area.left as f32, area.top as f32],
            tolerance: (FLATNESS / scale) * (FLATNESS / scale),
            start: [0.0; 2],
            last: [0.0; 2],
            coverage: Coverage::new(area.width as usize, area.height as usize),
        }
    }

    /// One byte per pixel, row after row.
    pub(crate) fn into_pixels(self) -> Vec<u8> {
        self.coverage.into_pixels()
    }

    fn add_curve(&mut self, [x0, y0]: [f32; 2], [x1, y1]: [f32; 2], end: [f32; 2], level: u32) {
        let [x2, y2] = end;
        let middle = [(x0 + 2.0 * x1 + x2) / 4.0, (y0 + 2.0 * y1 + y2) / 4.0];
        let dx = (x0 + x2) / 2.0 - middle[0];
        let dy = (y0 + y2) / 2.0 - middle[1];
        if level > 16 {
            return;
        }
        if dx * dx + dy * dy > self.tolerance {
            let first = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
            let second = [(x1 + x2) / 2.0, (y1 + y2) / 2.0];
            self.add_curve([x0, y0], first, middle, level + 1);
            self.add_curve(middle, second, end, level + 1);
        } else {
            self.line_to(x2, y2);
        }
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        // The original stores the points between two curves as whole numbers.
        self.start = [floorf(x), floorf(y)];
        self.last = self.start;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let pixels = |[x, y]: [f32; 2]| {
            [
                x * self.scale - self.origin[0],
                -y * self.scale - self.origin[1],
            ]
        };
        self.coverage.add_line(pixels(self.last), pixels([x, y]));
        self.last = [x, y];
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.add_curve(self.last, [x1, y1], [floorf(x), floorf(y)], 0);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        // Fonts with cubic curves are rare, so steps of the same length are good enough.
        const STEPS: u32 = 16;
        let [x0, y0] = self.last;
        for step in 1..=STEPS {
            let t = step as f32 / STEPS as f32;
            let s = 1.0 - t;
            let at = |p0: f32, p1: f32, p2: f32, p3: f32| {
                s * s * s * p0 + 3.0 * s * s * t * p1 + 3.0 * s * t * t * p2 + t * t * t * p3
            };
            self.line_to(at(x0, x1, x2, x), at(y0, y1, y2, y));
        }
    }

    fn close(&mut self) {
        self.line_to(self.start[0], self.start[1]);
    }
}

/// Adds up the area to the right of every line. Lines that go down add, and lines that go up take
/// away, so what is left is the area inside.
struct Coverage {
    width: usize,
    /// What every pixel adds to itself and to all pixels to its right. Each row has one more.
    changes: Vec<f32>,
}

impl Coverage {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            changes: vec![0.0; (width + 1) * height],
        }
    }

    fn add_line(&mut self, from: [f32; 2], to: [f32; 2]) {
        if from[1] == to[1] || self.width == 0 {
            return;
        }
        let (direction, [x0, y0], [x1, y1]) = if from[1] < to[1] {
            (1.0, from, to)
        } else {
            (-1.0, to, from)
        };
        let slope = (x1 - x0) / (y1 - y0);
        for (index, row) in self.changes.chunks_exact_mut(self.width + 1).enumerate() {
            let top = (index as f32).max(y0);
            let bottom = (index as f32 + 1.0).min(y1);
            if top >= bottom {
                continue;
            }
            let at = |y: f32| (x0 + (y - y0) * slope).clamp(0.0, self.width as f32);
            add_to_row(row, at(top), at(bottom), direction * (bottom - top));
        }
    }

    fn into_pixels(self) -> Vec<u8> {
        let rows = self.changes.chunks_exact(self.width + 1);
        let pixels = rows.flat_map(|row| {
            row[..self.width].iter().scan(0.0, |sum, change| {
                *sum += change;
                Some((fabsf(*sum) * 255.0 + 0.5) as u8)
            })
        });
        pixels.collect()
    }
}

/// Adds the area to the right of a line that goes from `x0` to `x1` within one row.
fn add_to_row(row: &mut [f32], x0: f32, x1: f32, height: f32) {
    let (left, right) = (x0.min(x1), x0.max(x1));
    let (first, last) = (floorf(left), ceilf(right));
    if last - first <= 1.0 {
        let covered = height * (1.0 - ((left + right) / 2.0 - first));
        row[first as usize] += covered;
        if let Some(next) = row.get_mut(first as usize + 1) {
            *next += height - covered;
        }
        return;
    }
    // The part of the line above a pixel is proportional to the part inside of it.
    let share = height / (right - left);
    let mut before = 0.0;
    for (column, change) in (first as usize..).zip(&mut row[first as usize..]) {
        let start = (column as f32).max(left);
        let end = (column as f32 + 1.0).min(right);
        let total = if start < end {
            let above = share * (start - left);
            let inside = share * (end - start);
            above + inside * (column as f32 + 1.0 - (start + end) / 2.0)
        } else {
            height
        };
        *change += total - before;
        before = total;
        if start >= end {
            break;
        }
    }
}
