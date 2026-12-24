// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Reboots of the console.
//!
//! - [`MODULE`] stands in front of `bpc`, so that the power menu, the screen for fatal errors and
//!   homebrew restart the console in the way that the user prefers.
//! - [`AMS_MODULE`] is the port `bpc:ams`, where the other system modules report crashes. The first
//!   program that sets a payload there also starts the
//!   [initialization](ams_mitm_core::initialization).

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod ams;
mod mitm;

pub use ams::{AMS_MODULE, AtmosphereInterfaceClient, IAtmosphereInterface};
pub use mitm::{BpcMitmInterfaceClient, IBpcMitmInterface, MODULE};
