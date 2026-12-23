// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The display of the console and a text console on it.
//!
//! The boot loader, the crash screen of the secure monitor and the `boot`
//! module all turn the display on with the same sequence. What differs is a
//! [`Stage`] and the program's [`DisplayHardware`].
//!
//! ```
//! # use ams_display::{Display, DisplayHardware};
//! # use core::fmt::Write;
//! fn show_error<H: DisplayHardware>(display: &mut Display<H>) {
//!     display.initialize();
//!     let _ = writeln!(display.console(), "Something is wrong.");
//!     display.flush();
//!     display.show(100);
//! }
//! ```

#![no_std]
#![deny(unsafe_code)]

#[cfg(test)]
extern crate std;

mod console;
mod crash_report;
mod display;
mod font;
#[allow(unsafe_code)]
mod frame_buffer;
mod hardware;
pub mod registers;
mod tables;

pub use console::Console;
pub use crash_report::write_crash_report;
pub use display::{Display, LcdVendor, Stage};
pub use font::{GLYPH_HEIGHT, GLYPH_WIDTH};
pub use frame_buffer::{FrameBuffer, HEIGHT, PIXEL_COUNT, STRIDE, WIDTH};
pub use hardware::DisplayHardware;
