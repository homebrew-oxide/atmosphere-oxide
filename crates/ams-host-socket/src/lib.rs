// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Connections from programs on a computer to system modules.
//!
//! A module opens a port with a name, and programs on the computer connect to it. The module only
//! needs these traits, whatever carries the data to the computer.
//!
//! No function tells why it failed. The computer can go away at any time, and all a module can do
//! is to wait for the next connection.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::sync::Arc;

/// Opens ports for programs on a computer.
#[doc(alias = "htcs")]
pub trait HostSockets: Send + Sync {
    /// Opens a socket with the name of a port. Dropping it closes the port.
    #[doc(alias("Socket", "Bind"))]
    fn bind(&self, port: &str) -> Option<Arc<dyn HostListener>>;
}

/// A port that programs on a computer can connect to.
pub trait HostListener: Send + Sync {
    /// Allows connections, and returns whether this worked.
    fn listen(&self) -> bool;

    /// Waits for the next connection.
    fn accept(&self) -> Option<Arc<dyn HostConnection>>;

    /// Closes the port, so that [`accept`](Self::accept) returns in other threads.
    fn close(&self);
}

/// A connection with a program on a computer. Dropping it closes the connection.
pub trait HostConnection: Send + Sync {
    /// Sends the start of the data, and returns the number of bytes.
    fn send(&self, data: &[u8]) -> Option<usize>;

    /// Waits for data and returns the number of bytes, which is zero at the end of the connection.
    #[doc(alias = "Recv")]
    fn receive(&self, buffer: &mut [u8]) -> Option<usize>;

    /// Ends the connection, so that calls in other threads return.
    #[doc(alias = "Shutdown")]
    fn shut_down(&self);

    /// Sends all of the data, and returns whether this worked.
    fn send_all(&self, mut data: &[u8]) -> bool {
        while !data.is_empty() {
            match self.send(data) {
                Some(count) if count > 0 => data = &data[count.min(data.len())..],
                _ => return false,
            }
        }
        true
    }

    /// Fills the buffer, and returns whether this worked.
    fn receive_exact(&self, buffer: &mut [u8]) -> bool {
        let mut size = 0;
        while size < buffer.len() {
            match self.receive(&mut buffer[size..]) {
                Some(count) if count > 0 => size += count,
                _ => return false,
            }
        }
        true
    }
}
