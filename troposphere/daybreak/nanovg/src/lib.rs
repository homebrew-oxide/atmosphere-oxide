// SPDX-License-Identifier: Zlib
// Copyright (c) 2020 Adubbz, Mikko Mononen memon@inside.org

//! The part of [NanoVG] that daybreak draws with: filled shapes with colors, gradients and
//! shadows, and text. This is an altered version and not the original software.
//!
//! A [`Canvas`] turns calls into a [`Frame`] with triangles, uniforms and glyphs, at the same
//! positions as the original. A [`Renderer`] draws the frame with deko3d.
//!
//! [NanoVG]: https://github.com/memononen/nanovg

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod atlas;
mod canvas;
mod paint;
mod path;
mod renderer;
#[cfg(feature = "software")]
mod software;
mod text;

pub use ams_truetype::{FaceParsingError, Font};
pub use canvas::{Call, Canvas, Frame, MAX_TEXTURES, Shape, TextStyle, TextureId, TextureUpdate};
pub use paint::{Color, Paint, Scissor, Uniforms};
pub use path::{Contour, Path, Vertex};
pub use renderer::Renderer;
#[cfg(feature = "software")]
pub use software::Picture;
pub use text::VerticalAlign;
