// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

//! The part of daybreak that does not need the console: the menus that install a system update
//! from the SD card, and the client of `ams:su`.
//!
//! [`Daybreak`] gets the input of each frame, reaches the console through a [`System`], and draws
//! on a [`Context`](nanovg::Context).

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod buttons;
mod draw;
mod input;
mod log;
mod menu;
mod menus;
mod system;
mod update;

pub use draw::FONT;
pub use menu::{Daybreak, SCREEN_HEIGHT, SCREEN_WIDTH};
pub use system::System;
pub use update::{UpdateInformation, UpdateService, UpdateValidationInfo};
