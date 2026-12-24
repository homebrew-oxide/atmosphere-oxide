// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the boot loader shows.

use core::fmt::{self, Write};

use ams_common::FatalErrorContext;
use ams_display::{Console, Display, DisplayHardware, GLYPH_HEIGHT, HEIGHT, write_crash_report};

const BRIGHTNESS: u32 = 100;

fn show<H: DisplayHardware>(display: &mut Display<H>) {
    display.flush();
    if !display.is_initialized() {
        display.initialize();
    }
    display.show(BRIGHTNESS);
}

fn show_text<H: DisplayHardware>(
    display: &mut Display<H>,
    write: impl FnOnce(&mut Console<'_>) -> fmt::Result,
) {
    // Writing to the console never fails.
    _ = write(&mut display.console());
    show(display);
}

/// Shows an image, or the name of the system if there is none.
pub fn show_start<H: DisplayHardware>(display: &mut Display<H>, image: &[u32]) {
    if image.iter().any(|pixel| *pixel != 0) {
        display
            .frame_buffer_mut()
            .pixels_mut()
            .copy_from_slice(image);
        show(display);
    } else {
        show_text(display, |console| {
            console.set_row(HEIGHT / GLYPH_HEIGHT / 2);
            write!(console, "{:^158}", "Atmosphère")
        });
    }
}

/// Shows why the console does not start.
#[doc(alias = "ShowFatalError")]
pub fn show_error<H: DisplayHardware>(display: &mut Display<H>, error: &dyn fmt::Display) {
    show_text(display, |console| {
        writeln!(console, "A fatal error occurred when running Fusée.")?;
        writeln!(console, "{error}\n\nPress POWER to reboot.")
    });
}

/// Shows a report about a crash of the system.
pub fn show_report<H: DisplayHardware>(
    display: &mut Display<H>,
    report: &FatalErrorContext,
    saved: ams_results::Result,
) {
    show_text(display, |console| {
        write_crash_report(console, report, saved)
    });
}

#[cfg(test)]
mod tests {
    use ams_display::{FrameBuffer, PIXEL_COUNT, Stage};
    use ams_exo_soc::fuse::HardwareType;
    use bytemuck::Zeroable;

    use super::*;
    use crate::hardware::DisplayDevices;
    use crate::testing::{Model, TestPlatform};

    /// Returns the picture and whether the display is on.
    fn picture(draw: impl FnOnce(&mut Display<DisplayDevices<TestPlatform>>)) -> (Vec<u32>, bool) {
        let platform = TestPlatform::new(Model::Icosa);
        let pixels = Box::leak(vec![0; PIXEL_COUNT].into_boxed_slice());
        // SAFETY: No device uses the address.
        #[allow(unsafe_code)]
        let frame_buffer = unsafe { FrameBuffer::new(pixels.as_mut_array().unwrap(), 0) };
        let mut display = Display::new(
            DisplayDevices::new(&platform),
            HardwareType::Icosa,
            Stage::BootLoader,
            frame_buffer,
        );
        draw(&mut display);
        let is_on = display.is_initialized();
        (display.frame_buffer_mut().pixels().to_vec(), is_on)
    }

    #[test]
    fn shows_the_image_or_the_name() {
        let mut image = vec![0; PIXEL_COUNT];
        let (name, is_on) = picture(|display| show_start(display, &image));
        assert!(is_on);
        let row = HEIGHT / GLYPH_HEIGHT / 2 * GLYPH_HEIGHT;
        let lines = name.chunks(ams_display::STRIDE);
        let columns = lines
            .clone()
            .filter(|line| line.iter().any(|pixel| *pixel != 0));
        assert!((40..=80).contains(&columns.count()));
        for line in lines {
            assert_eq!(line[..row], [0; HEIGHT][..row]);
            assert!(line[row + GLYPH_HEIGHT..].iter().all(|pixel| *pixel == 0));
        }

        image[PIXEL_COUNT - 1] = 0xFF12_3456;
        let (picture, _) = picture(|display| show_start(display, &image));
        assert!(picture == image);
    }

    #[test]
    fn errors_replace_the_picture() {
        let error = |text: &'static str| picture(move |display| show_error(display, &text)).0;
        assert!(error("one") != error("two"));
        let image = vec![1; PIXEL_COUNT];
        let (late, _) = picture(|display| {
            show_start(display, &image);
            show_error(display, &"one");
        });
        assert!(late == error("one"));

        let report = FatalErrorContext::zeroed();
        let (picture, is_on) = picture(|display| show_report(display, &report, Ok(())));
        assert!(is_on && picture.iter().any(|pixel| *pixel != 0));
    }
}
