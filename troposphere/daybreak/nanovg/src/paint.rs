// SPDX-License-Identifier: Zlib
// Copyright (c) 2020 Adubbz, Mikko Mononen memon@inside.org

//! Colors and gradients, and how the fragment shader gets them.

use bytemuck::{Pod, Zeroable};
use libm::sqrtf;

use crate::path::FRINGE_WIDTH;

/// Red, green, blue and alpha, not multiplied with each other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub [f32; 4]);

impl Color {
    pub const fn rgb(red: u8, green: u8, blue: u8) -> Self {
        Self::rgba(red, green, blue, 255)
    }

    pub const fn rgba(red: u8, green: u8, blue: u8, alpha: u8) -> Self {
        Self([
            red as f32 / 255.0,
            green as f32 / 255.0,
            blue as f32 / 255.0,
            alpha as f32 / 255.0,
        ])
    }

    fn premultiplied(self) -> [f32; 4] {
        let [red, green, blue, alpha] = self.0;
        [red * alpha, green * alpha, blue * alpha, alpha]
    }
}

/// The first two rows of a matrix, column after column.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Transform([f32; 6]);

impl Transform {
    const IDENTITY: Self = Self::translation(0.0, 0.0);

    const fn translation(x: f32, y: f32) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, x, y])
    }

    /// The columns of the inverse matrix, as the shader stores them.
    fn inverse(&self) -> [[f32; 4]; 3] {
        let [a, b, c, d, e, f] = self.0.map(f64::from);
        let inverse = 1.0 / (a * d - c * b);
        let column = |x: f64, y: f64, z: f32| [(x * inverse) as f32, (y * inverse) as f32, z, 0.0];
        [
            column(d, -b, 0.0),
            column(-c, a, 0.0),
            column(c * f - d * e, b * e - a * f, 1.0),
        ]
    }
}

/// What a shape is filled with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paint {
    transform: Transform,
    /// Half of the size of the inner color.
    extent: [f32; 2],
    radius: f32,
    feather: f32,
    inner: Color,
    outer: Color,
}

impl From<Color> for Paint {
    fn from(color: Color) -> Self {
        Self {
            transform: Transform::IDENTITY,
            extent: [0.0; 2],
            radius: 0.0,
            feather: 1.0,
            inner: color,
            outer: color,
        }
    }
}

impl Paint {
    /// Goes from one color at `start` to another at `end`.
    pub fn linear_gradient(start: [f32; 2], end: [f32; 2], inner: Color, outer: Color) -> Self {
        /// Far enough that only one edge of the box is visible.
        const LARGE: f32 = 1e5;
        let (mut dx, mut dy) = (end[0] - start[0], end[1] - start[1]);
        let length = sqrtf(dx * dx + dy * dy);
        if length > 0.0001 {
            dx /= length;
            dy /= length;
        } else {
            (dx, dy) = (0.0, 1.0);
        }
        let (x, y) = (start[0] - dx * LARGE, start[1] - dy * LARGE);
        Self {
            transform: Transform([dy, -dx, dx, dy, x, y]),
            extent: [LARGE, LARGE + length * 0.5],
            radius: 0.0,
            feather: length.max(1.0),
            inner,
            outer,
        }
    }

    /// A rounded rectangle with a blurred edge, for shadows. `area` is left, top, width and height.
    pub fn box_gradient(
        area: [f32; 4],
        radius: f32,
        feather: f32,
        inner: Color,
        outer: Color,
    ) -> Self {
        let [x, y, width, height] = area;
        Self {
            transform: Transform::translation(x + width * 0.5, y + height * 0.5),
            extent: [width * 0.5, height * 0.5],
            radius,
            feather: feather.max(1.0),
            inner,
            outer,
        }
    }
}

/// The area that limits what is drawn: left, top, width and height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scissor(pub [f32; 4]);

/// What the fragment shader does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
enum ShaderKind {
    Gradient = 0,
    Stencil = 2,
    Text = 3,
}

/// The value of `texType` for a texture with only alpha.
const TEXTURE_ALPHA: i32 = 2;

/// The uniforms of the fragment shader, in the `std140` layout.
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub struct Uniforms {
    pub(crate) scissor_matrix: [[f32; 4]; 3],
    pub(crate) paint_matrix: [[f32; 4]; 3],
    pub(crate) inner_color: [f32; 4],
    pub(crate) outer_color: [f32; 4],
    pub(crate) scissor_extent: [f32; 2],
    pub(crate) scissor_scale: [f32; 2],
    pub(crate) extent: [f32; 2],
    pub(crate) radius: f32,
    pub(crate) feather: f32,
    pub(crate) stroke_multiplier: f32,
    pub(crate) stroke_threshold: f32,
    pub(crate) texture_type: i32,
    pub(crate) kind: i32,
}

impl Uniforms {
    /// For drawing into the stencil buffer only.
    pub const STENCIL: Self = Self {
        scissor_matrix: [[0.0; 4]; 3],
        paint_matrix: [[0.0; 4]; 3],
        inner_color: [0.0; 4],
        outer_color: [0.0; 4],
        scissor_extent: [0.0; 2],
        scissor_scale: [0.0; 2],
        extent: [0.0; 2],
        radius: 0.0,
        feather: 0.0,
        stroke_multiplier: 0.0,
        stroke_threshold: -1.0,
        texture_type: 0,
        kind: ShaderKind::Stencil as i32,
    };

    pub(crate) fn fill(paint: &Paint, scissor: Option<Scissor>) -> Self {
        let (scissor_matrix, scissor_extent) = match scissor {
            None => ([[0.0; 4]; 3], [1.0; 2]),
            Some(Scissor([x, y, width, height])) => {
                let half = [width.max(0.0) * 0.5, height.max(0.0) * 0.5];
                let transform = Transform::translation(x + half[0], y + half[1]);
                (transform.inverse(), half)
            }
        };
        Self {
            scissor_matrix,
            paint_matrix: paint.transform.inverse(),
            inner_color: paint.inner.premultiplied(),
            outer_color: paint.outer.premultiplied(),
            scissor_extent,
            scissor_scale: [1.0 / FRINGE_WIDTH; 2],
            extent: paint.extent,
            radius: paint.radius,
            feather: paint.feather,
            stroke_multiplier: 1.0,
            stroke_threshold: -1.0,
            texture_type: 0,
            kind: ShaderKind::Gradient as i32,
        }
    }

    pub(crate) fn text(color: Color, scissor: Option<Scissor>) -> Self {
        Self {
            radius: 0.0,
            feather: 0.0,
            texture_type: TEXTURE_ALPHA,
            kind: ShaderKind::Text as i32,
            ..Self::fill(&color.into(), scissor)
        }
    }
}
