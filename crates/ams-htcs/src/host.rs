// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;

use ams_host_socket::{HostConnection, HostListener, HostSockets};
use ams_tma::{MessageFlags, Name, SocketAddress};

use crate::socket::{Socket, Sockets};

struct Listener(Socket<'static>);
struct Connection(Socket<'static>);

impl HostSockets for &'static Sockets {
    fn bind(&self, port: &str) -> Option<Arc<dyn HostListener>> {
        let socket = self.socket().ok()?;
        let address = SocketAddress::new(Name::ANY, Name::new(port));
        socket.bind(&address).ok()?;
        Some(Arc::new(Listener(socket)))
    }
}

impl HostListener for Listener {
    fn listen(&self) -> bool {
        self.0.listen(0).is_ok()
    }

    fn accept(&self) -> Option<Arc<dyn HostConnection>> {
        let (socket, _) = self.0.accept().ok()?;
        Some(Arc::new(Connection(socket)))
    }

    fn close(&self) {
        // It fails only if the socket is closed already.
        let _ = self.0.close();
    }
}

impl HostConnection for Connection {
    fn send(&self, data: &[u8]) -> Option<usize> {
        self.0.send(data, MessageFlags::empty()).ok()
    }

    fn receive(&self, buffer: &mut [u8]) -> Option<usize> {
        self.0.recv(buffer, MessageFlags::empty()).ok()
    }

    /// Closes the socket. Shutting it down would leave the calls waiting for the answer of the
    /// computer.
    fn shut_down(&self) {
        let _ = self.0.close();
    }

    /// Asks for everything at once, which is faster for large sizes.
    fn receive_exact(&self, buffer: &mut [u8]) -> bool {
        buffer.is_empty() || self.0.recv(buffer, MessageFlags::WAIT_ALL) == Ok(buffer.len())
    }
}
