// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sockets on a development computer, which programs there connect to by name.
//!
//! ```no_run
//! use ams_htcs::*;
//! use ams_sm::ServiceManager;
//!
//! static SOCKETS: Sockets = Sockets::new();
//!
//! # fn main() -> ams_sf::Result {
//! SOCKETS.open(&ServiceManager::open()?, &Config::default())?;
//! # Ok(())
//! # }
//!
//! fn echo() -> Result<(), SocketError> {
//!     let listener = SOCKETS.socket()?;
//!     listener.bind(&SocketAddress::new(Name::ANY, Name::new("echo")))?;
//!     listener.listen(1)?;
//!     // This waits for the computer too.
//!     let (socket, _) = listener.accept()?;
//!     let mut data = [0; 0x100];
//!     while let size @ 1.. = socket.recv(&mut data, MessageFlags::empty())? {
//!         socket.send(&data[..size], MessageFlags::empty())?;
//!     }
//!     Ok(())
//! }
//! ```
//!
//! Sockets work without a computer: they keep their name and options and get a counterpart on the
//! computer when they need one. A listening socket survives the end of the connection, but one with a
//! peer does not.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod host;
mod remote;
mod set;
mod socket;
mod table;

pub use ams_tma::{
    FcntlCommand, MessageFlags, NAME_SIZE, Name, SESSION_COUNT_MAX, SOCKET_COUNT_MAX, ShutdownType,
    SocketAddress, SocketError, StatusFlags,
};
pub use set::SocketSet;
pub use socket::{Config, Socket, Sockets};
