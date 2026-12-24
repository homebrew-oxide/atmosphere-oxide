// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Connections to a development computer.

use ams_htcs::{MessageFlags, Name, Socket, SocketAddress, SocketError, Sockets};

use crate::transport::{Disconnected, Listener, Stream, Transport};

/// The name of the port for GDB.
pub const PORT: &str = "iywys@$gdb";

/// The computer that is connected to the console.
#[derive(Clone, Copy, Debug)]
pub struct Htcs(pub &'static Sockets);

impl Transport for Htcs {
    type Listener = Socket<'static>;
    type Stream = Socket<'static>;

    fn bind(&self) -> Result<Self::Listener, Disconnected> {
        let socket = self.0.socket()?;
        socket.bind(&SocketAddress::new(Name::ANY, Name::new(PORT)))?;
        Ok(socket)
    }
}

impl Listener for Socket<'static> {
    type Stream = Self;

    fn listen(&self) -> Result<(), Disconnected> {
        Ok(Socket::listen(self, 0)?)
    }

    fn accept(&self) -> Result<Self::Stream, Disconnected> {
        let (stream, _) = Socket::accept(self)?;
        Ok(stream)
    }
}

impl Stream for Socket<'static> {
    fn receive(&self, data: &mut [u8]) -> Result<usize, Disconnected> {
        match self.recv(data, MessageFlags::empty())? {
            0 => Err(Disconnected),
            size => Ok(size),
        }
    }

    fn send(&self, mut data: &[u8]) -> Result<(), Disconnected> {
        while !data.is_empty() {
            let size = Socket::send(self, data, MessageFlags::empty())?;
            data = &data[size..];
        }
        Ok(())
    }

    fn shut_down(&self) {
        // Other than a shutdown, this also ends calls that wait. It is already closed if this fails.
        let _ = self.close();
    }
}

impl From<SocketError> for Disconnected {
    fn from(_: SocketError) -> Self {
        Self
    }
}
