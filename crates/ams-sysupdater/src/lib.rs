// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service `ams:su`, which installs a system update from a directory on the SD card.
//!
//! A client looks at the directory, checks its contents, chooses it, lets the service copy the
//! contents, and installs them at the end. The console has to start again afterwards.
//!
//! - [`MODULE`] is the part of the program with the server. The program calls [`set_up`] first.
//! - [`SystemUpdateService`] has the commands of [`ISystemUpdateInterface`]. It uses the console
//!   through [`Console`].

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod apply;
mod async_task;
mod console;
mod content_meta;
mod interface;
mod module;
mod package;
mod service;
#[allow(unsafe_code)]
mod transfer_buffer;

pub use console::Console;
pub use content_meta::ContentMetas;
pub use interface::*;
pub use module::{Configuration, MODULE, set_up};
pub use service::SystemUpdateService;
