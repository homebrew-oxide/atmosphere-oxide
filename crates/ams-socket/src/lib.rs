// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Network sockets over the services `bsd:s` and `bsd:u`.
//!
//! ```no_run
//! use core::net::{Ipv4Addr, SocketAddrV4};
//!
//! use ams_mem::StaticMemory;
//! use ams_sm::ServiceManager;
//! use ams_socket::*;
//!
//! // The service uses the memory for the data of the sockets.
//! #[repr(C, align(0x1000))]
//! struct Pages(StaticMemory<{ 4 * Config::SYSTEM_LIGHT.tcp_socket_memory_size() }>);
//!
//! static MEMORY: Pages = Pages(StaticMemory::new());
//! static SOCKETS: Sockets = Sockets::new();
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let services = ServiceManager::open()?;
//! SOCKETS.open(&services, &Config::SYSTEM_LIGHT, MEMORY.0.take())?;
//!
//! let listener = SOCKETS.socket(Family::INET, SocketType::STREAM, Protocol::TCP)?;
//! listener.set_option(Level::SOCKET, SocketOption::SO_REUSEADDR, &1i32.to_ne_bytes())?;
//! listener.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 8080).into())?;
//! listener.listen(1)?;
//! let (client, _) = listener.accept()?;
//! let mut data = [0; 0x100];
//! let size = client.recv(&mut data, MessageFlags::empty())?;
//! client.send(&data[..size], MessageFlags::empty())?;
//! # Ok(())
//! # }
//! ```

#![no_std]
#![forbid(unsafe_code)]

/// Declares integers with named values. The service can use others.
macro_rules! numbers {
    ($($(#[$meta:meta])* pub struct $name:ident($type:ty) { $($(#[$value_meta:meta])* $value:ident = $number:expr,)+ })+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, bytemuck::Pod, bytemuck::Zeroable)]
        #[repr(transparent)]
        pub struct $name(pub $type);

        impl $name {
            $($(#[$value_meta])* pub const $value: Self = Self($number);)+
        }
    )+};
}

pub(crate) use numbers;

mod client;
mod config;
mod errno;
pub mod interface;
mod types;

pub use client::{Socket, Sockets};
pub use config::*;
pub use errno::*;
pub use types::*;
