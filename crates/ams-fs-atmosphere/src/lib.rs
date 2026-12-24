// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Files on the SD card that Atmosphère uses in place of those of the system.
//!
//! - [`mount_code_for_atmosphere`] and [`mount_code_for_atmosphere_with_redirection`] give the
//!   loader the code of a program, which can come from the SD card.
//! - [`mount_sd_card_error_report_directory_for_atmosphere`] is for the error reports.
//!
//! The functions that start with `open` return the same file systems without a name.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod code;
mod error_report;

pub use code::{
    ProgramCode, mount_code_for_atmosphere, mount_code_for_atmosphere_with_redirection,
    open_code_for_atmosphere, open_code_for_atmosphere_with_redirection,
};
pub use error_report::{
    mount_sd_card_error_report_directory_for_atmosphere, open_sd_card_error_report_directory,
};
