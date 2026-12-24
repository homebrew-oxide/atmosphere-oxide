// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How the picture gets to the screen.

use core::fmt;

use nx_display::{Framebuffer, NativeWindow, PixelFormat};
use nx_services::nv::{self, Driver};
use nx_services::vi::{Display, DisplayService, LayerFlags, PowerState, ServiceType};
use nx_services::{ServiceManager, lbl};
use nx_sf::{Kernel, Result, ResultCode, Transport};

use crate::canvas::{HEIGHT, WIDTH};

/// In front of everything else.
#[doc(alias = "FatalLayerZ")]
const LAYER_Z: i32 = 100;

/// The memory that the graphics driver borrows.
#[doc(alias = "__nx_nv_transfermem_size")]
pub const DRIVER_MEMORY_SIZE: usize = 0x40000;

/// The error for a display that the console does not have.
#[doc(alias = "vi::ResultNotFound")]
const DISPLAY_NOT_FOUND: ResultCode = ResultCode::new(114, 7);

fn set_up<T: Transport>(
    service: &DisplayService<T>,
    name: &str,
    set_up: impl FnOnce(&Display<T>) -> Result<()>,
) -> Result<()> {
    match service.open_display(name) {
        Ok(display) => set_up(&display),
        Err(DISPLAY_NOT_FOUND) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Opens a window that covers the whole screen, on the display of the console and on others.
#[doc(alias = "PrepareScreenForDrawing")]
fn open_window<K: Kernel>(services: &ServiceManager<K>) -> Result<(Display<K>, NativeWindow<K>)> {
    let has_new_commands = services.version().at_least(3, 0, 0);
    let service = DisplayService::open(services, ServiceType::MANAGER)?;
    // Hides what programs show.
    let _ = service.set_content_visibility(false);

    set_up(&service, "Internal", |display| {
        display.set_power_state(match has_new_commands {
            true => PowerState::ON,
            false => PowerState::ON_DEPRECATED,
        })?;
        display.set_alpha(1.0)
    })?;
    set_up(&service, "External", |display| display.set_alpha(1.0))?;

    let display = service.open_default_display()?;
    let (width, height) = display.logical_resolution()?;
    if has_new_commands {
        display.set_magnification(0, 0, width, height)?;
    }

    let layer = display.create_stray_layer(LayerFlags(0))?;
    // The picture has two thirds of the size of the layer.
    let (layer_width, layer_height) = (WIDTH as i32 * 3 / 2, HEIGHT as i32 * 3 / 2);
    layer.set_size(layer_width, layer_height)?;
    layer.set_z(LAYER_Z)?;
    layer.set_position(
        ((width - layer_width) / 2) as f32,
        ((height - layer_height) / 2) as f32,
    )?;
    Ok((display, NativeWindow::from_layer(layer)?))
}

/// What has to stay open as long as the screen shows the crash.
pub struct Picture<K: Kernel> {
    _framebuffer: Framebuffer<K>,
    display: Display<K>,
}

impl<K: Kernel> fmt::Debug for Picture<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Picture")
            .field("display", &self.display.id())
            .finish_non_exhaustive()
    }
}

/// Shows the image that is in the memory which `K` allocates for devices.
#[doc(alias = "ShowFatal")]
pub fn show<K: Kernel>(services: &ServiceManager<K>) -> Result<Picture<K>> {
    let (display, window) = open_window(services)?;
    let service_type = nv::ServiceType::SYSTEM;
    let driver = Driver::open(services, service_type, None, DRIVER_MEMORY_SIZE)?;
    let format = PixelFormat::RGB_565;
    let mut framebuffer = Framebuffer::create(&driver, window, WIDTH, HEIGHT, format, 1)?;
    framebuffer.begin()?.end()?;
    Ok(Picture {
        _framebuffer: framebuffer,
        display,
    })
}

/// Turns the light of the screen on.
///
/// # Panics
///
/// Panics if the service is not there.
#[doc(alias = "BacklightControlTask")]
pub fn turn_on_backlight<T: Transport>(services: &ServiceManager<T>) {
    let backlight = crate::expect(lbl::Backlight::open(services));
    let _ = backlight.switch_backlight_on(0);
}
