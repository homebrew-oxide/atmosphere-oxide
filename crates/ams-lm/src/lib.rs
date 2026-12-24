// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Logs of all programs.
//!
//! [`initialize`] sends the lines of [`ams_diag::log!`] to the service `lm`. Each line becomes one
//! or more [packets](Packet) with the text and with where it comes from.
//!
//! [`LogManager`] is the server. It collects the packets of all programs and writes them to files
//! on the SD card, and to a program on a computer that connects to it. The service `lm:get` returns
//! only the text.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod buffer;
mod client;
mod interface;
mod packet;
mod platform;
mod sd_card;
mod server;
mod writer;

pub use client::{finalize, initialize, initialize_with_session, open_log_getter, set_destination};
pub use interface::*;
pub use packet::{Chunk, ChunkKey, Chunks, Packet, PacketFlags, PacketHeader, Packets, TextParser};
pub use platform::{Config, Console, Platform};
pub use server::{LOG_GETTER_SERVICE_NAME, LOG_SERVICE_NAME, LogManager, Server};
pub use writer::PacketWriter;
