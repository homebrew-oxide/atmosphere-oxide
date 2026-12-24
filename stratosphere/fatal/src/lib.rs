// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The program that stops the console after a crash.
//!
//! [`Service`] gets the errors of other programs and looks at the process that failed. The rest are
//! the tasks for an [`Incident`]: they write a report to the SD card, show the crash on the screen,
//! turn the sound off and restart the console when the user wants to.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

extern crate alloc;

pub mod canvas;
mod clock;
mod config;
mod crash;
mod debug;
mod display;
mod events;
#[allow(unsafe_code)]
mod font;
#[allow(unsafe_code)]
mod kernel;
mod logo;
mod power;
mod repair;
mod report;
mod screen;
mod service;
mod sound;

pub use clock::Clocks;
pub use config::Config;
pub use crash::{Crash, DUMP_SIZE, Incident};
pub use display::{Picture, show, turn_on_backlight};
pub use events::Events;
pub use font::open_fonts;
pub use kernel::{Horizon, lend_image};
pub use power::{restart_on_button, stop_state_transitions, watch_battery};
pub use repair::{check_repair_status, is_repair_tool_inserted};
pub use report::write_report;
pub use screen::draw;
pub use service::{Service, System};
pub use sound::stop_sound;

/// Returns the value of a request that a client of `nx-services` made.
///
/// # Panics
///
/// Ends the program with the error if there is one.
#[track_caller]
pub fn expect<T>(result: nx_sf::Result<T>) -> T {
    ams_os::expect_success(result.map_err(|error| {
        let error = ams_results::Error::check(error.raw());
        error.expect_err("an error is not zero")
    }))
}
