// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A server for the remote protocol of GDB.
//!
//! [`GdbServer`] waits for a debugger on a [`Transport`]. The debugger lists the processes, attaches
//! to one, looks at its memory and registers, and stops it with breakpoints and watchpoints. In
//! GDB, use `target extended-remote` with the address of the console and [`tcp::PORT`], or with the
//! address that the computer has for [`htcs::PORT`]. Then use `attach`.

#![no_std]
#![deny(unsafe_code)]

#[cfg(test)]
extern crate std;

mod annex;
mod branch;
mod commands;
mod debug_registers;
mod documents;
mod either;
mod events;
pub mod htcs;
mod monitor;
mod packet;
mod process;
mod registers;
mod server;
mod signal;
pub mod tcp;
mod text;
mod transport;

pub use debug_registers::DebugRegisters;
pub use either::Either;
pub use server::GdbServer;
pub use signal::Signal;
pub use transport::{Disconnected, Listener, Stream, Transport};
