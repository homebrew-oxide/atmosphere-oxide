// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

//! The screen and the GPU.

use alloc::vec::Vec;

use ams_daybreak::{SCREEN_HEIGHT, SCREEN_WIDTH};
use ams_nanovg::{Frame, Renderer};
use deko3d::{
    ClearValue, ColorMask, ColorState, ColorWriteState, CommandBuffer, CommandList, Device,
    DeviceConfig, Error, Image, ImageFlags, ImageFormat, ImageLayout, ImageLayoutConfig, MemBlock,
    MemBlockFlags, Queue, QueueConfig, QueueFlags, RasterizerState, Scissor, Shader, Swapchain,
    Viewport,
};
use nx::app::Services;
use nx::services::nv::{DEFAULT_TRANSFER_MEMORY_SIZE, Driver, ServiceType};
use nx::{Horizon, Result, ResultCode, fs};
use nx_display::NativeWindow;

use crate::console::file_error;
#[cfg(feature = "screenshot")]
use crate::screenshot::Screenshot;

const NUM_IMAGES: usize = 2;
/// The module number of the results of deko3d.
const DEKO3D_MODULE: u32 = 359;

pub struct Graphics {
    // Waits for the GPU before the rest goes away.
    queue: Queue<Horizon>,
    renderer: Renderer<Horizon>,
    swapchain: Swapchain<Horizon>,
    /// Commands that clear each image and draw to it.
    clear: [CommandList<Horizon>; NUM_IMAGES],
    #[cfg(feature = "screenshot")]
    screenshot: Screenshot,
}

/// The code of the driver or the window, or else the one of deko3d.
fn graphics_error(error: Error) -> ResultCode {
    let code = ResultCode::new(DEKO3D_MODULE, error.kind() as u32);
    error.code().unwrap_or(code)
}

impl Graphics {
    pub fn new(services: &Services) -> Result<Self> {
        let shaders = [
            fs::read("romfs:/shaders/fill_vsh.dksh").map_err(file_error)?,
            fs::read("romfs:/shaders/fill_aa_fsh.dksh").map_err(file_error)?,
        ];
        Self::set_up(services, &shaders).map_err(graphics_error)
    }

    fn set_up(services: &Services, shaders: &[Vec<u8>; 2]) -> deko3d::Result<Self> {
        let (sm, applet) = (&services.sm, services.applet.as_ref());
        let driver = Driver::open(sm, ServiceType::AUTO, applet, DEFAULT_TRANSFER_MEMORY_SIZE)?;
        let device = Device::new(&driver, DeviceConfig::default())?;
        let config = QueueConfig {
            flags: QueueFlags::GRAPHICS,
            ..QueueConfig::default()
        };
        let queue = Queue::new(&device, &config)?;

        let render = ImageFlags::USAGE_RENDER | ImageFlags::HW_COMPRESSION;
        let stencil = create_image(&device, ImageFormat::S8, render)?;
        let present = render | ImageFlags::USAGE_PRESENT;
        let images = [
            create_image(&device, ImageFormat::Rgba8Unorm, present)?,
            create_image(&device, ImageFormat::Rgba8Unorm, present)?,
        ];
        let window = NativeWindow::open_default(sm, applet)?;
        let swapchain = Swapchain::new(&device, window, &images)?;
        let mut commands = CommandBuffer::new(&device);
        let clear = [
            clear(&mut commands, &images[0], &stencil)?,
            clear(&mut commands, &images[1], &stencil)?,
        ];

        let [vertex, fragment] = shaders;
        let shaders = [
            load_shader(&device, vertex)?,
            load_shader(&device, fragment)?,
        ];
        Ok(Self {
            queue,
            renderer: Renderer::new(&device, [SCREEN_WIDTH, SCREEN_HEIGHT], shaders)?,
            swapchain,
            clear,
            #[cfg(feature = "screenshot")]
            screenshot: Screenshot::default(),
        })
    }

    /// Draws a frame on the screen. Waits until there is room for it.
    pub fn show(&mut self, frame: &Frame) -> Result<()> {
        self.draw(frame).map_err(graphics_error)
    }

    fn draw(&mut self, frame: &Frame) -> deko3d::Result<()> {
        let slot = self.queue.acquire_image(&mut self.swapchain)?;
        self.queue.submit(&self.clear[slot])?;
        self.renderer.draw(&mut self.queue, frame)?;
        #[cfg(feature = "screenshot")]
        self.screenshot
            .take(&mut self.queue, &self.swapchain.images()[slot])?;
        self.queue.present_image(&mut self.swapchain, slot)
    }
}

// Allowed for the GPU, which runs shaders without checks.
#[allow(unsafe_code)]
fn load_shader(device: &Device<Horizon>, file: &[u8]) -> deko3d::Result<Shader<Horizon>> {
    // SAFETY: the files are a part of this program. The shaders in them only use their inputs and
    // outputs, and the uniforms and the texture that the renderer binds.
    unsafe { Shader::load(device, file) }
}

fn create_image(
    device: &Device<Horizon>,
    format: ImageFormat,
    flags: ImageFlags,
) -> deko3d::Result<Image<Horizon>> {
    let layout = ImageLayout::new(&ImageLayoutConfig {
        flags,
        ..ImageLayoutConfig::new(format, SCREEN_WIDTH, SCREEN_HEIGHT)
    })?;
    let size = (layout.size() as u32).next_multiple_of(deko3d::MEMBLOCK_ALIGNMENT);
    let flags = MemBlockFlags::GPU_CACHED | MemBlockFlags::IMAGE;
    Image::new(&layout, &MemBlock::new(device, size, flags)?, 0)
}

fn clear(
    commands: &mut CommandBuffer<Horizon>,
    image: &Image<Horizon>,
    stencil: &Image<Horizon>,
) -> deko3d::Result<CommandList<Horizon>> {
    let viewport = Viewport {
        x: 0.0,
        y: 0.0,
        width: SCREEN_WIDTH as f32,
        height: SCREEN_HEIGHT as f32,
        near: 0.0,
        far: 1.0,
    };
    let scissor = Scissor {
        x: 0,
        y: 0,
        width: SCREEN_WIDTH,
        height: SCREEN_HEIGHT,
    };
    commands.bind_render_targets(&[&image.view()], Some(&stencil.view()));
    commands.set_viewports(0, &[viewport]);
    commands.set_scissors(0, &[scissor]);
    commands.clear_color(0, ColorMask::RGBA, ClearValue::Float([0.0, 0.0, 0.0, 1.0]));
    commands.clear_depth_stencil(None, 0xFF, 0);
    commands.bind_rasterizer_state(&RasterizerState::default());
    commands.bind_color_state(&ColorState::default());
    commands.bind_color_write_state(&ColorWriteState::default());
    commands.finish()
}
