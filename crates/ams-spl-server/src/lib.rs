// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The server side of the secure platform services.
//!
//! A [`SecureMonitorManager`] in a `static` does the work, and [`Service`] has the commands of all
//! interfaces in `ams-spl`. A program connects them with an [`ams_sf::ServerManager`]. What is below
//! the server, the secure monitor and the memory of the security engine, is a [`Platform`]. On the
//! console that is `ams_spl::smc::Console`.

#![no_std]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod console;
#[allow(unsafe_code)]
mod engine;
mod key_slots;
pub mod limits;
mod manager;
#[allow(unsafe_code)]
mod platform;
mod service;

pub use manager::{KeySources, SecureMonitorManager};
pub use platform::{EngineMemory, Platform};
pub use service::Service;
