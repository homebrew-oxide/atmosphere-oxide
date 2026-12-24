// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Profiles with settings for the services of the system.
//!
//! The background agent of the system downloads profiles and imports them through `sprof:bg`.
//! Other system modules read their values through `sprof:sp`, and get an event after an update.
//! [`Profiles`] is the server for both.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod importer;
mod interface;
mod observer;
mod save_data;
mod server;
mod service;
mod types;

pub use interface::*;
pub use save_data::{SaveData, SystemSaveData};
pub use server::{BG_AGENT_SERVICE_NAME, Profiles, SYSTEM_PROCESS_SERVICE_NAME, Server};
pub use types::*;
