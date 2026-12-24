// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Error reports of the system.
//!
//! Programs submit [`ContextEntry`]s, which are fields in categories. For every category the server
//! keeps the last entry. When a program reports an error, the server writes everything it has into a
//! report, which is a file with MessagePack. Reports and their attachments are in the save data of
//! the server with a journal, or they go to the SD card.
//!
//! [`ErrorReports`] is the server. What it needs from the rest of the system is a [`Platform`], and
//! [`Console`] is the one for the console. The clients are [`ContextClient`] for the service
//! `erpt:c` and [`SessionClient`] for `erpt:r`.

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod cipher;
mod console;
mod files;
mod forced_shutdown;
mod format;
mod ids;
mod interface;
mod journal;
mod notifiable;
mod platform;
mod record;
mod reporter;
mod server;
mod service;
mod storage_info;
mod storages;
mod types;

pub use cipher::PublicKey;
pub use console::Console;
pub use ids::{CategoryId, FieldId, FieldInfo};
pub use interface::*;
pub use platform::{ErrorLog, Platform, SAVE_DATA, SaveDataSettings, Storages, SystemInfo};
pub use record::ContextRecord;
pub use server::{Config, ErrorReports, Server};
pub use storages::SystemStorages;
pub use types::*;
