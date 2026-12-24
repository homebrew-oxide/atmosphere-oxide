// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Commands from programs on a computer.
//!
//! A [`ShellServer`] waits for a connection on a port and reads commands from it. A
//! [`CommandProcessor`] handles them and answers with the functions of the [`Shell`], which also
//! starts programs and follows their processes.
//!
//! Only `cs` in the crate `ams-cs` has commands. This crate knows all of them, but answers each
//! one with an error.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod command;
mod server;
mod shell;

use ams_sf::ServerManager;

pub use command::{
    Command, CommandHeader, CommandProcessor, Response, ResponseHeader, Unsupported,
};
pub use server::ShellServer;
pub use shell::{SendGuard, Shell, launch_program};

/// The number of sessions of the service `htc:tenv`.
#[doc(alias = "Port_HtcTenv")]
pub const TARGET_ENVIRONMENT_SESSIONS: usize = 6;

/// Serves `htc:tenv`.
#[doc(alias("GetServerManager", "StartServer"))]
pub type Server = ServerManager<1, TARGET_ENVIRONMENT_SESSIONS, 0, TARGET_ENVIRONMENT_SESSIONS, 16>;
