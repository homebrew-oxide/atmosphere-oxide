// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Configuration on the SD card.
//!
//! - [`SdCard`] opens the card as soon as the services that it needs are there. It also finds the
//!   flags of programs, which are empty files with a name.
//! - [`Overrides`] has the contents of `override_config.ini` and decides what replaces a program
//!   when it starts, depending on the buttons that the user holds.
//!
//! Both work in a `static`. What they need from the system comes through the traits
//! [`SdCardAccess`] and [`Console`].

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod override_config;
mod overrides;
mod sd_card;

pub use ams_sm::{OverrideFlags, OverrideStatus};
pub use overrides::{Console, OverrideLocale, Overrides};
pub use sd_card::{REQUIRED_SERVICES, SdCard, SdCardAccess};
