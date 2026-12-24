// SPDX-License-Identifier: Zlib
// Copyright (c) 2020 Adubbz, Mikko Mononen memon@inside.org

//! Records what to draw.

use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use ams_truetype::Font;

use crate::paint::{Color, Paint, Scissor, Uniforms};
use crate::path::{Contour, Path, Tessellator, Vertex};
use crate::text::{FontSize, Glyphs, Pen, Pixels, Quad, Row, VerticalAlign, break_lines};

/// The width and height of the first texture for glyphs.
const FIRST_TEXTURE_SIZE: u32 = 512;
const MAX_TEXTURE_SIZE: u32 = 2048;
/// There are never more textures. Their numbers are smaller than this.
pub const MAX_TEXTURES: usize = 4;

/// The number of a texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureId(pub(crate) u8);

/// A change of the textures. All of them come before the first call of a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextureUpdate {
    /// A new texture with one byte for each pixel. It can take the number of an old one.
    Create {
        id: TextureId,
        width: u32,
        height: u32,
    },
    /// Sets whole rows.
    Write {
        id: TextureId,
        rows: Range<u32>,
        pixels: Vec<u8>,
    },
}

/// The triangles of a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Contours that need the stencil buffer to find out what is inside.
    Fill {
        contours: Range<usize>,
        /// A triangle strip around all contours.
        bounds: Range<u32>,
    },
    /// A contour whose fan covers exactly the inside.
    ConvexFill { contours: Range<usize> },
    /// Triangles with a texture.
    Triangles {
        vertices: Range<u32>,
        texture: TextureId,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub shape: Shape,
    pub uniforms: Uniforms,
}

/// Everything that a renderer needs for one picture. The colors are multiplied with their alpha.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub textures: Vec<TextureUpdate>,
    pub vertices: Vec<Vertex>,
    pub contours: Vec<Contour>,
    pub calls: Vec<Call>,
}

impl Frame {
    fn clear(&mut self) {
        self.textures.clear();
        self.vertices.clear();
        self.contours.clear();
        self.calls.clear();
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TextStyle {
    /// In pixels.
    pub size: f32,
    pub align: VerticalAlign,
    pub color: Color,
}

#[derive(Clone, Copy, Debug)]
struct Texture {
    id: TextureId,
    width: u32,
    height: u32,
}

/// Draws shapes and text in pixels from the upper left corner.
#[derive(Debug)]
pub struct Canvas<'f> {
    frame: Frame,
    tessellator: Tessellator,
    scissor: Option<Scissor>,
    glyphs: Glyphs<'f>,
    textures: Vec<Texture>,
    /// The texture that gets new glyphs.
    current: usize,
}

impl<'f> Canvas<'f> {
    pub fn new(font: Font<'f>) -> Self {
        Self {
            frame: Frame::default(),
            tessellator: Tessellator::default(),
            scissor: None,
            glyphs: Glyphs::new(font, FIRST_TEXTURE_SIZE, FIRST_TEXTURE_SIZE),
            textures: vec![],
            current: 0,
        }
    }

    /// Returns what was drawn since [`begin_frame`](Self::begin_frame).
    pub fn end_frame(&mut self) -> &Frame {
        self.flush_glyphs();
        if self.current > 0 {
            // Keep only the last texture and the ones of the same size.
            self.textures.truncate(self.current + 1);
            self.textures.rotate_right(1);
            let Texture { width, height, .. } = self.textures[0];
            self.textures
                .retain(|texture| texture.width >= width && texture.height >= height);
            self.current = 0;
        }
        &self.frame
    }

    pub fn begin_frame(&mut self) {
        self.frame.clear();
        self.scissor = None;
        if self.textures.is_empty() {
            self.create_texture(FIRST_TEXTURE_SIZE, FIRST_TEXTURE_SIZE);
        }
    }

    /// Limits what is drawn from now on.
    pub fn set_scissor(&mut self, scissor: Option<Scissor>) {
        self.scissor = scissor;
    }

    pub fn fill(&mut self, path: &Path, paint: impl Into<Paint>) {
        let Frame {
            vertices, contours, ..
        } = &mut self.frame;
        let first = contours.len();
        let fill = self.tessellator.fill(path, vertices, contours);
        let contours = first..contours.len();
        let shape = if fill.is_convex {
            Shape::ConvexFill { contours }
        } else {
            let start = vertices.len() as u32;
            let [left, top, right, bottom] = fill.bounds;
            vertices.extend(
                [[right, bottom], [right, top], [left, bottom], [left, top]]
                    .map(|[x, y]| Vertex::new(x, y, 0.5, 1.0)),
            );
            Shape::Fill {
                contours,
                bounds: start..start + 4,
            }
        };
        self.frame.calls.push(Call {
            shape,
            uniforms: Uniforms::fill(&paint.into(), self.scissor),
        });
    }

    /// Draws one line of text from `x` on.
    pub fn text(&mut self, x: f32, y: f32, style: &TextStyle, text: &str) {
        let size = FontSize::new(style.size);
        let mut pen = Pen::new(&self.glyphs, size, x, y, style.align);
        let mut start = self.frame.vertices.len() as u32;
        for character in text.chars() {
            let quad = match pen.advance(&mut self.glyphs, character, Pixels::Needed) {
                Ok(quad) => quad,
                Err(_) => {
                    // The glyphs so far are in the old texture.
                    self.draw_glyphs(start, style.color);
                    start = self.frame.vertices.len() as u32;
                    if !self.next_texture() {
                        break;
                    }
                    let Ok(quad) = pen.advance(&mut self.glyphs, character, Pixels::Needed) else {
                        break;
                    };
                    quad
                }
            };
            self.add_quad(quad);
        }
        self.draw_glyphs(start, style.color);
    }

    fn add_quad(&mut self, quad: Quad) {
        let [left, top, right, bottom] = quad.position;
        let [u0, v0, u1, v1] = quad.texture;
        let upper_left = Vertex::new(left, top, u0, v0);
        let upper_right = Vertex::new(right, top, u1, v0);
        let lower_left = Vertex::new(left, bottom, u0, v1);
        let lower_right = Vertex::new(right, bottom, u1, v1);
        self.frame.vertices.extend([
            upper_left,
            lower_right,
            upper_right,
            upper_left,
            lower_left,
            lower_right,
        ]);
    }

    fn draw_glyphs(&mut self, start: u32, color: Color) {
        let vertices = start..self.frame.vertices.len() as u32;
        if vertices.is_empty() {
            return;
        }
        self.frame.calls.push(Call {
            shape: Shape::Triangles {
                vertices,
                texture: self.textures[self.current].id,
            },
            uniforms: Uniforms::text(color, self.scissor),
        });
    }

    /// The width of one line of text.
    pub fn text_width(&mut self, size: f32, text: &str) -> f32 {
        let size = FontSize::new(size);
        let mut pen = Pen::new(&self.glyphs, size, 0.0, 0.0, VerticalAlign::Top);
        for character in text.chars() {
            // Only the pixels need room.
            let _ = pen.advance(&mut self.glyphs, character, Pixels::Unneeded);
        }
        pen.x
    }

    /// Draws text in lines that are not wider than `width`. `line_height` is relative to the size.
    pub fn text_box(
        &mut self,
        x: f32,
        mut y: f32,
        width: f32,
        line_height: f32,
        style: &TextStyle,
        mut text: &str,
    ) {
        let size = FontSize::new(style.size);
        let step = self.glyphs.line_height(size) * line_height;
        let mut rows = Vec::new();
        loop {
            break_lines(&mut self.glyphs, size, width, text, &mut rows);
            let Some(&Row { next, .. }) = rows.last() else {
                return;
            };
            for row in &rows {
                self.text(x, y, style, &text[row.start..row.end]);
                y += step;
            }
            text = &text[next..];
        }
    }

    /// The bottom of the last line that [`text_box`](Self::text_box) draws from 0 on.
    pub fn text_box_height(
        &mut self,
        width: f32,
        line_height: f32,
        size: f32,
        mut text: &str,
    ) -> f32 {
        let size = FontSize::new(size);
        let row_height = self.glyphs.line_height(size);
        let mut rows = Vec::new();
        let (mut y, mut bottom) = (0.0, 0.0);
        loop {
            break_lines(&mut self.glyphs, size, width, text, &mut rows);
            let Some(&Row { next, .. }) = rows.last() else {
                return bottom;
            };
            for _ in &rows {
                bottom = y + row_height;
                y += row_height * line_height;
            }
            text = &text[next..];
        }
    }

    fn create_texture(&mut self, width: u32, height: u32) {
        let is_used = |id| self.textures.iter().any(|texture| texture.id == id);
        let id = (0..).map(TextureId).find(|&id| !is_used(id));
        let id = id.expect("there are never more than MAX_TEXTURES");
        self.textures.push(Texture { id, width, height });
        self.frame
            .textures
            .push(TextureUpdate::Create { id, width, height });
    }

    /// Goes on with an empty texture, which is larger than the last one if that is possible.
    fn next_texture(&mut self) -> bool {
        self.flush_glyphs();
        if self.current + 1 == MAX_TEXTURES {
            return false;
        }
        if self.current + 1 == self.textures.len() {
            let Texture { width, height, .. } = self.textures[self.current];
            let (width, height) = if width > height {
                (width, height * 2)
            } else {
                (width * 2, height)
            };
            if width > MAX_TEXTURE_SIZE || height > MAX_TEXTURE_SIZE {
                self.create_texture(MAX_TEXTURE_SIZE, MAX_TEXTURE_SIZE);
            } else {
                self.create_texture(width, height);
            }
        }
        self.current += 1;
        let Texture { width, height, .. } = self.textures[self.current];
        self.glyphs.reset(width, height);
        true
    }

    fn flush_glyphs(&mut self) {
        if let Some((rows, pixels)) = self.glyphs.take_changes() {
            self.frame.textures.push(TextureUpdate::Write {
                id: self.textures[self.current].id,
                rows,
                pixels: pixels.to_vec(),
            });
        }
    }
}
