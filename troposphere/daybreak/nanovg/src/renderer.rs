// SPDX-License-Identifier: Zlib
// Copyright (c) 2020 Adubbz, Mikko Mononen memon@inside.org

//! Draws frames with deko3d.

use core::ops::Range;
use core::slice;

use bytemuck::{bytes_of, cast_slice};
use deko3d::{
    Barrier, BlendFactor, BlendState, BlitFlags, BlockRange, ColorState, ColorWriteState,
    CommandBuffer, CompareOp, DepthStencilState, Device, Face, Fence, Filter, Image,
    ImageDescriptorSet, ImageFlags, ImageFormat, ImageLayout, ImageLayoutConfig, ImageRect,
    InvalidateFlags, MEMBLOCK_ALIGNMENT, MemBlock, MemBlockFlags, Primitive, Queue,
    RasterizerState, Result, Sampler, SamplerDescriptorSet, Shader, Stage, StageFlags, StencilOp,
    UNIFORM_BUF_ALIGNMENT, VtxAttribSize, VtxAttribState, VtxAttribType, VtxBufferState, WrapMode,
    make_texture_handle,
};
use nx_sf::Kernel;

use crate::canvas::{Call, Frame, MAX_TEXTURES, Shape, TextureId, TextureUpdate};
use crate::paint::Uniforms;
use crate::path::{Contour, Vertex};

const ATTRIBUTES: [VtxAttribState; 2] = [attribute(0), attribute(8)];

const fn attribute(offset: u32) -> VtxAttribState {
    VtxAttribState {
        buffer_id: 0,
        is_fixed: false,
        offset,
        size: VtxAttribSize::Size2x32,
        ty: VtxAttribType::Float,
        is_bgra: false,
    }
}

/// The vertices of one frame.
struct VertexBuffer<K: Kernel> {
    block: MemBlock<K>,
    /// Signaled when the GPU has read the vertices.
    is_free: Option<Fence<K>>,
}

/// Draws frames to the render target that is bound. Next to the color, it needs a stencil buffer
/// that is 0 everywhere, and it leaves it that way.
#[allow(missing_debug_implementations)]
pub struct Renderer<K: Kernel> {
    commands: CommandBuffer<K>,
    shaders: [Shader<K>; 2],
    /// The width and height of the picture.
    view: [f32; 2],
    view_uniforms: BlockRange<K>,
    uniforms: BlockRange<K>,
    descriptors: ImageDescriptorSet<K>,
    samplers: SamplerDescriptorSet<K>,
    textures: [Option<Image<K>>; MAX_TEXTURES],
    /// The GPU can still read one while the next frame is written to the other.
    vertices: [Option<VertexBuffer<K>>; 2],
}

fn new_block<K: Kernel>(device: &Device<K>, size: usize) -> Result<MemBlock<K>> {
    let size = (size as u32).next_multiple_of(MEMBLOCK_ALIGNMENT);
    MemBlock::new(device, size, MemBlockFlags::default())
}

impl<K: Kernel> Renderer<K> {
    /// `shaders` are `shaders/fill_vsh.glsl` and `shaders/fill_aa_fsh.glsl`.
    pub fn new(device: &Device<K>, view: [u32; 2], shaders: [Shader<K>; 2]) -> Result<Self> {
        let samplers = SamplerDescriptorSet::new(device, 1)?;
        let sampler = Sampler {
            min_filter: Filter::Linear,
            mag_filter: Filter::Linear,
            wrap_mode: [WrapMode::ClampToEdge; 3],
            ..Sampler::default()
        };
        samplers.write(0, &sampler.descriptor())?;
        let uniforms = new_block(device, 1)?;
        Ok(Self {
            commands: CommandBuffer::new(device),
            shaders,
            view: view.map(|size| size as f32),
            view_uniforms: uniforms.range(0..UNIFORM_BUF_ALIGNMENT)?,
            uniforms: uniforms.range(UNIFORM_BUF_ALIGNMENT..UNIFORM_BUF_ALIGNMENT * 2)?,
            descriptors: ImageDescriptorSet::new(device, MAX_TEXTURES as u32)?,
            samplers,
            textures: [const { None }; MAX_TEXTURES],
            vertices: [None, None],
        })
    }

    pub fn draw(&mut self, queue: &mut Queue<K>, frame: &Frame) -> Result<()> {
        self.update_textures(queue, &frame.textures)?;
        if frame.calls.is_empty() {
            return Ok(());
        }
        self.vertices.swap(0, 1);
        let vertices = self.write_vertices(queue.device(), &frame.vertices)?;
        self.bind_state(&vertices);
        for call in &frame.calls {
            self.record(call, &frame.contours);
        }
        let done = queue.submit(&self.commands.finish()?)?;
        if let Some(buffer) = &mut self.vertices[0] {
            buffer.is_free = Some(done);
        }
        Ok(())
    }

    fn write_vertices(&mut self, device: &Device<K>, vertices: &[Vertex]) -> Result<BlockRange<K>> {
        let bytes: &[u8] = cast_slice(vertices);
        let buffer = match self.vertices[0].take() {
            Some(buffer) if buffer.block.size() as usize >= bytes.len() => {
                if let Some(is_free) = &buffer.is_free {
                    is_free.wait(None)?;
                }
                buffer
            }
            _ => VertexBuffer {
                block: new_block(device, bytes.len())?,
                is_free: None,
            },
        };
        buffer.block.write(0, bytes)?;
        let range = buffer.block.whole();
        self.vertices[0] = Some(buffer);
        Ok(range)
    }

    fn update_textures(&mut self, queue: &mut Queue<K>, updates: &[TextureUpdate]) -> Result<()> {
        if updates.is_empty() {
            return Ok(());
        }
        // The last frame can still use the textures.
        queue.wait_idle()?;
        for update in updates {
            match update {
                &TextureUpdate::Create { id, width, height } => {
                    self.create_texture(queue.device(), id, width, height)?;
                }
                TextureUpdate::Write { id, rows, pixels } => {
                    self.copy_rows(queue.device(), *id, rows, pixels)?;
                }
            }
        }
        let invalidate = InvalidateFlags::IMAGE | InvalidateFlags::DESCRIPTORS;
        self.commands.barrier(Barrier::Full, invalidate);
        queue.submit(&self.commands.finish()?)?;
        Ok(())
    }

    fn create_texture(
        &mut self,
        device: &Device<K>,
        id: TextureId,
        width: u32,
        height: u32,
    ) -> Result<()> {
        let layout = ImageLayout::new(&ImageLayoutConfig {
            flags: ImageFlags::empty(),
            ..ImageLayoutConfig::new(ImageFormat::R8Unorm, width, height)
        })?;
        let size = (layout.size() as u32).next_multiple_of(MEMBLOCK_ALIGNMENT);
        let flags = MemBlockFlags::default() | MemBlockFlags::IMAGE;
        let image = Image::new(&layout, &MemBlock::new(device, size, flags)?, 0)?;
        let descriptor = image.view().descriptor(false, false)?;
        self.descriptors.write(id.0.into(), &descriptor)?;
        self.textures[usize::from(id.0)] = Some(image);
        Ok(())
    }

    fn copy_rows(
        &mut self,
        device: &Device<K>,
        id: TextureId,
        rows: &Range<u32>,
        pixels: &[u8],
    ) -> Result<()> {
        let Some(image) = &self.textures[usize::from(id.0)] else {
            return Ok(());
        };
        let block = new_block(device, pixels.len())?;
        block.write(0, pixels)?;
        let height = rows.end - rows.start;
        let area = ImageRect {
            y: rows.start,
            ..ImageRect::new(pixels.len() as u32 / height, height)
        };
        self.commands.copy_buffer_to_image(
            &(&block.whole()).into(),
            &image.view(),
            &area,
            BlitFlags::empty(),
        );
        Ok(())
    }

    fn bind_state(&mut self, vertices: &BlockRange<K>) {
        let commands = &mut self.commands;
        commands.bind_shaders(StageFlags::GRAPHICS, &self.shaders.each_ref());
        commands.bind_image_descriptor_set(&self.descriptors);
        commands.bind_sampler_descriptor_set(&self.samplers);
        commands.bind_vtx_attrib_state(&ATTRIBUTES);
        commands.bind_vtx_buffer_state(&[VtxBufferState {
            stride: size_of::<Vertex>() as u32,
            divisor: 0,
        }]);
        commands.bind_vtx_buffers(0, slice::from_ref(vertices));
        commands.push_constants(&self.view_uniforms, 0, bytes_of(&self.view));
        commands.bind_uniform_buffers(Stage::Vertex, 0, slice::from_ref(&self.view_uniforms));
        commands.bind_uniform_buffers(Stage::Fragment, 0, slice::from_ref(&self.uniforms));
        commands.bind_rasterizer_state(&RasterizerState::default());
        commands.bind_color_write_state(&ColorWriteState::default());
        commands.bind_depth_stencil_state(&DepthStencilState::default());
        commands.bind_color_state(&ColorState {
            blend_enable_mask: 1,
            ..ColorState::default()
        });
        commands.bind_blend_states(
            0,
            &[BlendState {
                src_color_blend_factor: BlendFactor::One,
                dst_color_blend_factor: BlendFactor::InvSrcAlpha,
                src_alpha_blend_factor: BlendFactor::One,
                dst_alpha_blend_factor: BlendFactor::InvSrcAlpha,
                ..BlendState::default()
            }],
        );
    }

    fn set_uniforms(&mut self, uniforms: &Uniforms) {
        self.commands
            .push_constants(&self.uniforms, 0, bytes_of(uniforms));
    }

    fn draw_vertices(&mut self, primitive: Primitive, vertices: &Range<u32>) {
        let count = vertices.end - vertices.start;
        if count > 0 {
            self.commands.draw(primitive, count, 1, vertices.start, 0);
        }
    }

    fn record(&mut self, call: &Call, contours: &[Contour]) {
        match &call.shape {
            Shape::Fill {
                contours: range,
                bounds,
            } => self.record_fill(&contours[range.clone()], bounds, &call.uniforms),
            Shape::ConvexFill { contours: range } => {
                self.set_uniforms(&call.uniforms);
                for contour in &contours[range.clone()] {
                    self.draw_vertices(Primitive::TriangleFan, &contour.fill);
                    self.draw_vertices(Primitive::TriangleStrip, &contour.fringe);
                }
            }
            Shape::Triangles { vertices, texture } => {
                self.set_uniforms(&call.uniforms);
                let handle = make_texture_handle(texture.0.into(), 0);
                self.commands.bind_textures(Stage::Fragment, 0, &[handle]);
                self.draw_vertices(Primitive::Triangles, vertices);
            }
        }
    }

    fn record_fill(&mut self, contours: &[Contour], bounds: &Range<u32>, uniforms: &Uniforms) {
        // Count how often the contours go around each pixel.
        self.commands.set_stencil(Face::FrontAndBack, 0xFF, 0, 0xFF);
        self.commands.bind_depth_stencil_state(&stencil_state(
            CompareOp::Always,
            StencilOp::Keep,
            [StencilOp::IncrWrap, StencilOp::DecrWrap],
        ));
        self.commands
            .bind_color_write_state(&ColorWriteState { masks: 0 });
        self.commands.bind_rasterizer_state(&RasterizerState {
            cull_mode: Face::None,
            ..RasterizerState::default()
        });
        self.set_uniforms(&Uniforms::STENCIL);
        for contour in contours {
            self.draw_vertices(Primitive::TriangleFan, &contour.fill);
        }

        self.commands
            .bind_color_write_state(&ColorWriteState::default());
        self.commands
            .bind_rasterizer_state(&RasterizerState::default());
        self.set_uniforms(uniforms);

        // The smooth edges outside of the shape.
        self.commands.bind_depth_stencil_state(&stencil_state(
            CompareOp::Equal,
            StencilOp::Keep,
            [StencilOp::Keep; 2],
        ));
        for contour in contours {
            self.draw_vertices(Primitive::TriangleStrip, &contour.fringe);
        }

        // The inside. This also clears the stencil buffer.
        self.commands.bind_depth_stencil_state(&stencil_state(
            CompareOp::NotEqual,
            StencilOp::Zero,
            [StencilOp::Zero; 2],
        ));
        self.draw_vertices(Primitive::TriangleStrip, bounds);
        self.commands
            .bind_depth_stencil_state(&DepthStencilState::default());
    }
}

/// `pass` is for the front and the back of the triangles.
fn stencil_state(compare: CompareOp, fail: StencilOp, pass: [StencilOp; 2]) -> DepthStencilState {
    DepthStencilState {
        stencil_test_enable: true,
        stencil_front_compare_op: compare,
        stencil_front_fail_op: fail,
        stencil_front_depth_fail_op: fail,
        stencil_front_pass_op: pass[0],
        stencil_back_compare_op: compare,
        stencil_back_fail_op: fail,
        stencil_back_depth_fail_op: fail,
        stencil_back_pass_op: pass[1],
        ..DepthStencilState::default()
    }
}
