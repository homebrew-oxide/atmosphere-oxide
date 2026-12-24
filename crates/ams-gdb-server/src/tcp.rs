// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Connections over TCP.

use core::net::{Ipv4Addr, SocketAddrV4};

use ams_socket::{Errno, Family, MessageFlags, Protocol, Shutdown, Socket, SocketType, Sockets};

use crate::transport::{Disconnected, Listener, Stream, Transport};

/// The port for GDB.
#[doc(alias = "ListenPort_GdbServer")]
pub const PORT: u16 = 22225;

/// The network of the console.
#[derive(Clone, Copy, Debug)]
pub struct Tcp(pub &'static Sockets);

impl Transport for Tcp {
    type Listener = Socket<'static>;
    type Stream = Socket<'static>;

    fn bind(&self) -> Result<Self::Listener, Disconnected> {
        let socket = self
            .0
            .socket(Family::INET, SocketType::STREAM, Protocol::TCP)?;
        socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT).into())?;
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
        loop {
            match self.recv(data, MessageFlags::empty()) {
                Ok(0) => return Err(Disconnected),
                Err(Errno::EAGAIN) => {}
                result => return Ok(result?),
            }
        }
    }

    fn send(&self, mut data: &[u8]) -> Result<(), Disconnected> {
        while !data.is_empty() {
            match Socket::send(self, data, MessageFlags::empty()) {
                Ok(size) => data = &data[size..],
                Err(Errno::EAGAIN) => {}
                Err(_) => return Err(Disconnected),
            }
        }
        Ok(())
    }

    fn shut_down(&self) {
        // It is already closed if this fails.
        let _ = self.shutdown(Shutdown::BOTH);
    }
}

impl From<Errno> for Disconnected {
    fn from(_: Errno) -> Self {
        Self
    }
}
