// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The first program of the system that has drivers.
//!
//! It gives pins and pads their initial state, finds out why the console started, shows the splash
//! screen, waits until the battery has enough charge, and then lets the process manager start the
//! rest of the system.
//!
//! No service for hardware runs yet, so the program has the drivers in itself. [`Board`] is what
//! [`prepare_console`] needs from the console. `main.rs` implements it with the drivers.

#![no_std]
#![forbid(unsafe_code)]

mod alignment;
mod battery_check;
mod board;
mod boot_reason;
mod clocks;
mod initial_state;
mod payload;
mod pictures;
mod pictures_tables;
mod pmic;
mod power;
mod rtc;
mod screen;
mod startup;
mod version;

pub use alignment::aligned;
pub use battery_check::check_battery;
pub use board::Board;
pub use boot_reason::detect_boot_reason;
pub use clocks::{AlwaysOn, Clocks, DeviceClock};
pub use initial_state::{is_usb_clock_valid, lower_pad_voltage, set_initial_clock_outputs};
pub use payload::{PAGE_SIZE, copy_payload};
pub use pmic::Pmic;
pub use power::{PowerAction, power_off};
pub use rtc::Rtc;
pub use screen::Screen;
pub use startup::prepare_console;
pub use version::{open_system_data, set_exact_version};
