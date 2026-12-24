// SPDX-License-Identifier: Zlib
// Copyright (c) 2020 Adubbz, Mikko Mononen memon@inside.org

//! Draws frames into memory with the same steps as the GPU, so that tests can look at them.

use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use libm::{fabsf, floorf, roundf, sqrtf};

use crate::canvas::{Frame, MAX_TEXTURES, Shape, TextureUpdate};
use crate::paint::Uniforms;
use crate::path::Vertex;

/// Steps between two pixels for the corners of triangles.
const SUBPIXELS: i64 = 256;

#[derive(Clone, Debug, Default)]
struct Texture {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Texture {
    /// Mixes the four pixels around a position.
    fn sample(&self, [u, v]: [f32; 2]) -> f32 {
        let x = u * self.width as f32 - 0.5;
        let y = v * self.height as f32 - 0.5;
        let (left, top) = (floorf(x), floorf(y));
        let (across, down) = (x - left, y - top);
        let pixel = |x: f32, y: f32| {
            let column = x.clamp(0.0, self.width as f32 - 1.0) as usize;
            let row = y.clamp(0.0, self.height as f32 - 1.0) as usize;
            f32::from(self.pixels[row * self.width + column]) / 255.0
        };
        let upper = pixel(left, top) * (1.0 - across) + pixel(left + 1.0, top) * across;
        let lower = pixel(left, top + 1.0) * (1.0 - across) + pixel(left + 1.0, top + 1.0) * across;
        upper * (1.0 - down) + lower * down
    }
}

/// A pixel of a triangle, with the values between its corners.
#[derive(Clone, Copy, Debug)]
struct Fragment {
    index: usize,
    position: [f32; 2],
    texture: [f32; 2],
    is_front: bool,
}

/// What happens to the pixels of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stencil {
    Off,
    /// Adds front sides and takes away back sides, without a color.
    Count,
    /// Draws where the count is 0.
    Outside,
    /// Draws where the count is not 0, and sets it to 0.
    Inside,
}

/// An image with a stencil buffer.
#[derive(Clone, Debug)]
pub struct Picture {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 4]>,
    stencil: Vec<u8>,
    textures: [Texture; MAX_TEXTURES],
}

impl Picture {
    /// Starts with opaque black.
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            pixels: vec![[0, 0, 0, 0xFF]; width * height],
            stencil: vec![0; width * height],
            textures: Default::default(),
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// Red, green, blue and alpha, row after row from the top.
    pub fn pixels(&self) -> &[[u8; 4]] {
        &self.pixels
    }

    pub fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        self.pixels[y * self.width + x]
    }

    pub fn draw(&mut self, frame: &Frame) {
        for update in &frame.textures {
            match update {
                TextureUpdate::Create { id, width, height } => {
                    let (width, height) = (*width as usize, *height as usize);
                    self.textures[usize::from(id.0)] = Texture {
                        width,
                        height,
                        pixels: vec![0; width * height],
                    };
                }
                TextureUpdate::Write { id, rows, pixels } => {
                    let texture = &mut self.textures[usize::from(id.0)];
                    let start = rows.start as usize * texture.width;
                    texture.pixels[start..][..pixels.len()].copy_from_slice(pixels);
                }
            }
        }

        let vertices =
            |range: &Range<u32>| &frame.vertices[range.start as usize..range.end as usize];
        for call in &frame.calls {
            let uniforms = &call.uniforms;
            match &call.shape {
                Shape::Fill { contours, bounds } => {
                    let contours = &frame.contours[contours.clone()];
                    for contour in contours {
                        self.fan(vertices(&contour.fill), uniforms, Stencil::Count);
                    }
                    for contour in contours {
                        self.strip(vertices(&contour.fringe), uniforms, Stencil::Outside);
                    }
                    self.strip(vertices(bounds), uniforms, Stencil::Inside);
                }
                Shape::ConvexFill { contours } => {
                    for contour in &frame.contours[contours.clone()] {
                        self.fan(vertices(&contour.fill), uniforms, Stencil::Off);
                        self.strip(vertices(&contour.fringe), uniforms, Stencil::Off);
                    }
                }
                Shape::Triangles {
                    vertices: range,
                    texture,
                } => {
                    let texture = self.textures[usize::from(texture.0)].clone();
                    for corners in vertices(range).as_chunks().0 {
                        self.triangle(corners, uniforms, Stencil::Off, Some(&texture));
                    }
                }
            }
        }
    }

    fn fan(&mut self, vertices: &[Vertex], uniforms: &Uniforms, stencil: Stencil) {
        for pair in vertices.get(1..).unwrap_or_default().windows(2) {
            self.triangle(&[vertices[0], pair[0], pair[1]], uniforms, stencil, None);
        }
    }

    fn strip(&mut self, vertices: &[Vertex], uniforms: &Uniforms, stencil: Stencil) {
        for (index, corners) in vertices.windows(3).enumerate() {
            let [a, b, c] = [corners[0], corners[1], corners[2]];
            // Every second triangle turns the other way.
            let corners = if index % 2 == 0 { [a, b, c] } else { [b, a, c] };
            self.triangle(&corners, uniforms, stencil, None);
        }
    }

    fn triangle(
        &mut self,
        corners: &[Vertex; 3],
        uniforms: &Uniforms,
        stencil: Stencil,
        texture: Option<&Texture>,
    ) {
        for fragment in rasterize(corners, self.width, self.height) {
            let count = &mut self.stencil[fragment.index];
            match stencil {
                Stencil::Count => {
                    *count = if fragment.is_front {
                        count.wrapping_add(1)
                    } else {
                        count.wrapping_sub(1)
                    };
                    continue;
                }
                _ if !fragment.is_front => continue,
                Stencil::Outside if *count != 0 => continue,
                Stencil::Inside if core::mem::take(count) == 0 => continue,
                _ => {}
            }
            let color = shade(uniforms, &fragment, texture);
            let pixel = &mut self.pixels[fragment.index];
            for (old, new) in pixel.iter_mut().zip(color) {
                let mixed = new + f32::from(*old) / 255.0 * (1.0 - color[3]);
                *old = roundf(mixed * 255.0) as u8;
            }
        }
    }
}

/// Finds the pixels whose center is inside of a triangle. A center on an edge between two triangles
/// belongs to one of them.
fn rasterize(
    corners: &[Vertex; 3],
    width: usize,
    height: usize,
) -> impl Iterator<Item = Fragment> + use<> {
    let snap = |value: f32| roundf(value * SUBPIXELS as f32) as i64;
    let cross = |[ax, ay]: [i64; 2], [bx, by]: [i64; 2], [cx, cy]: [i64; 2]| {
        (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)
    };
    let [a, mut b, mut c] = *corners;
    let [pa, mut pb, mut pc] = [a, b, c].map(|corner| [snap(corner.x), snap(corner.y)]);
    // The corners of the front go counterclockwise.
    let is_front = cross(pa, pb, pc) < 0;
    if is_front {
        (b, c) = (c, b);
        (pb, pc) = (pc, pb);
    }
    let area = cross(pa, pb, pc);

    let top = pa[1].min(pb[1]).min(pc[1]).div_euclid(SUBPIXELS).max(0);
    let bottom = pa[1].max(pb[1]).max(pc[1]).div_euclid(SUBPIXELS) + 1;
    let rows = if area == 0 {
        0..0
    } else {
        top..bottom.min(height as i64)
    };
    rows.flat_map(move |y| {
        let mut columns = 0..width as i64;
        let center = [SUBPIXELS / 2, y * SUBPIXELS + SUBPIXELS / 2];
        // The weight of each corner in the first column, and how much it changes with every column.
        let weights = [(pb, pc), (pc, pa), (pa, pb)].map(|(from, to)| {
            let first = cross(from, to, center);
            let step = (from[1] - to[1]) * SUBPIXELS;
            let is_top_or_left = to[1] < from[1] || (to[1] == from[1] && to[0] > from[0]);
            let spare = first - i64::from(!is_top_or_left);
            if step > 0 {
                columns.start = columns.start.max(-spare.div_euclid(step));
            } else if step < 0 {
                columns.end = columns.end.min(spare.div_euclid(-step) + 1);
            } else if spare < 0 {
                columns.end = 0;
            }
            (first, step)
        });
        columns.map(move |x| {
            let [wa, wb, wc] = weights.map(|(first, step)| (first + step * x) as f32 / area as f32);
            Fragment {
                index: y as usize * width + x as usize,
                position: [x as f32 + 0.5, y as f32 + 0.5],
                texture: [
                    a.u * wa + b.u * wb + c.u * wc,
                    a.v * wa + b.v * wb + c.v * wc,
                ],
                is_front,
            }
        })
    })
}

/// The fragment shader.
fn shade(uniforms: &Uniforms, fragment: &Fragment, texture: Option<&Texture>) -> [f32; 4] {
    let transform = |matrix: &[[f32; 4]; 3]| {
        let [x, y] = fragment.position;
        [0, 1].map(|row| matrix[0][row] * x + matrix[1][row] * y + matrix[2][row])
    };
    let mut scissor = 1.0;
    for (axis, distance) in transform(&uniforms.scissor_matrix).into_iter().enumerate() {
        let outside = fabsf(distance) - uniforms.scissor_extent[axis];
        scissor *= (0.5 - outside * uniforms.scissor_scale[axis]).clamp(0.0, 1.0);
    }
    if let Some(texture) = texture {
        let alpha = texture.sample(fragment.texture) * scissor;
        return uniforms.inner_color.map(|part| part * alpha);
    }

    let [u, v] = fragment.texture;
    let edge = ((1.0 - fabsf(u * 2.0 - 1.0)) * uniforms.stroke_multiplier).min(1.0) * v.min(1.0);
    let [x, y] = transform(&uniforms.paint_matrix);
    let radius = uniforms.radius;
    let dx = fabsf(x) - (uniforms.extent[0] - radius);
    let dy = fabsf(y) - (uniforms.extent[1] - radius);
    let (out_x, out_y) = (dx.max(0.0), dy.max(0.0));
    let distance = dx.max(dy).min(0.0) + sqrtf(out_x * out_x + out_y * out_y) - radius;
    let amount = ((distance + uniforms.feather * 0.5) / uniforms.feather).clamp(0.0, 1.0);
    core::array::from_fn(|part| {
        let (inner, outer) = (uniforms.inner_color[part], uniforms.outer_color[part]);
        (inner * (1.0 - amount) + outer * amount) * edge * scissor
    })
}
