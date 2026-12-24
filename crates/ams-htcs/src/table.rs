// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The sockets of the program, which do not need a computer.

use ams_os::Mutex;
use ams_os::thread::sleep;
use ams_tma::{
    FcntlCommand, MessageFlags, SOCKET_COUNT_MAX, ShutdownType, SocketAddress, SocketError,
    StatusFlags,
};
use ams_util::TimeSpan;

use crate::remote::{Remote, RemoteId, Service};
use crate::set::SocketSet;

type Result<T = ()> = core::result::Result<T, SocketError>;

/// How long [`Table::accept`] waits before it looks for a computer again.
const RETRY_INTERVAL: TimeSpan = TimeSpan::from_millis(500);

/// A socket with what the computer has to know about it.
#[derive(Debug)]
struct VirtualSocket {
    id: i32,
    /// The table keeps this one.
    remote: Option<RemoteId>,
    /// The number of the remote socket for the computer.
    primitive: Option<i32>,
    address: Option<SocketAddress>,
    backlog_count: Option<i32>,
    flags: Option<StatusFlags>,
}

impl VirtualSocket {
    /// Does on the computer what the program did before.
    #[doc(alias = "SetSocket")]
    fn set_up(&self, remote: &Remote<'_>) -> Result {
        if let Some(address) = &self.address {
            remote.bind(address)?;
        }
        if let Some(flags) = self.flags {
            remote.fcntl(FcntlCommand::SET_FLAGS, flags.bits())?;
        }
        if let Some(backlog_count) = self.backlog_count {
            remote.listen(backlog_count)?;
        }
        Ok(())
    }

    fn fcntl(&mut self, command: FcntlCommand, value: i32) -> Result<i32> {
        match command {
            FcntlCommand::SET_FLAGS => {
                self.flags = Some(StatusFlags::from_bits_retain(value));
                Ok(0)
            }
            FcntlCommand::GET_FLAGS => Ok(self.flags.unwrap_or_default().bits()),
            _ => Err(SocketError::EINVAL),
        }
    }

    /// An unbound socket has an empty address.
    fn has_address(&self, address: &SocketAddress) -> bool {
        let own = self.address.unwrap_or_default();
        own.family == address.family
            && own.peer_name.as_bytes() == address.peer_name.as_bytes()
            && own.port_name.as_bytes() == address.port_name.as_bytes()
    }
}

#[doc(alias = "VirtualSocketCollection")]
#[derive(Debug)]
pub(crate) struct VirtualSockets {
    list: [Option<VirtualSocket>; SOCKET_COUNT_MAX],
    next_id: i32,
}

impl VirtualSockets {
    pub const fn new() -> Self {
        Self {
            list: [const { None }; _],
            next_id: 1,
        }
    }

    pub fn clear(&mut self) {
        self.list.fill_with(|| None);
    }

    fn find(&mut self, id: i32) -> Result<&mut VirtualSocket> {
        self.list
            .iter_mut()
            .flatten()
            .find(|socket| socket.id == id)
            .ok_or(SocketError::EBADF)
    }

    #[doc(alias = "CreateId")]
    fn next_id(&mut self) -> i32 {
        loop {
            let id = self.next_id;
            self.next_id = id.checked_add(1).unwrap_or(1);
            if self.find(id).is_err() {
                return id;
            }
        }
    }
}

/// The sockets while there is a service.
pub(crate) struct Table<'a> {
    pub sockets: &'a Mutex<VirtualSockets>,
    pub service: &'a Service,
}

impl Table<'_> {
    /// Adds a socket and returns its ID.
    #[doc(alias = "CreateSocket")]
    pub fn create(&self, remote: Option<Remote<'_>>) -> Result<i32> {
        let mut sockets = self.sockets.lock();
        let id = sockets.next_id();
        let Some(place) = sockets.list.iter_mut().find(|place| place.is_none()) else {
            drop(sockets);
            if let Some(remote) = remote {
                remote.close();
            }
            return Err(SocketError::EMFILE);
        };
        *place = Some(VirtualSocket {
            id,
            remote: remote.map(Remote::keep),
            primitive: None,
            address: None,
            backlog_count: None,
            flags: None,
        });
        Ok(id)
    }

    pub fn close(&self, id: i32) -> Result {
        let socket = {
            let mut sockets = self.sockets.lock();
            let is_it = |place: &&mut Option<VirtualSocket>| {
                place.as_ref().is_some_and(|socket| socket.id == id)
            };
            let place = sockets.list.iter_mut().find(is_it);
            place.and_then(Option::take).ok_or(SocketError::EBADF)?
        };
        if let Some(remote) = socket.remote {
            self.service.take(remote).close();
        }
        Ok(())
    }

    /// Returns the socket on the computer if there is one already.
    #[doc(alias = "GetSocket")]
    fn existing(&self, id: i32) -> Result<Option<Remote<'_>>> {
        let mut sockets = self.sockets.lock();
        let remote = sockets.find(id)?.remote;
        Ok(remote.map(|remote| self.service.share(remote)))
    }

    /// Returns the socket on the computer, or creates it. Without a computer there is none.
    #[doc(alias = "FetchSocket")]
    fn fetch(&self, id: i32) -> Result<Option<Remote<'_>>> {
        match self.existing(id)? {
            Some(remote) => Ok(Some(remote)),
            None => Ok(self.realize(id)),
        }
    }

    #[doc(alias = "RealizeSocket")]
    fn realize(&self, id: i32) -> Option<Remote<'_>> {
        let remote = self.service.socket().ok()?;
        let existing = {
            let mut sockets = self.sockets.lock();
            match sockets.find(id) {
                Ok(socket) => match socket.remote {
                    // Another thread was faster.
                    Some(existing) => Some(self.service.share(existing)),
                    None => {
                        // Upstream ignores errors here too. The next call for the socket fails.
                        let _ = socket.set_up(&remote);
                        socket.remote = Some(self.service.share(remote.id()).keep());
                        return Some(remote);
                    }
                },
                Err(_) => None,
            }
        };
        remote.close();
        existing
    }

    pub fn bind(&self, id: i32, address: &SocketAddress) -> Result {
        if let Some(remote) = self.existing(id)? {
            return remote.bind(address);
        }
        let mut sockets = self.sockets.lock();
        let mut others = sockets.list.iter().flatten();
        let is_in_use = others.any(|socket| socket.has_address(address));
        let socket = sockets.find(id)?;
        if socket.address.is_some() {
            return Err(SocketError::EINVAL);
        }
        if is_in_use {
            return Err(SocketError::EADDRINUSE);
        }
        socket.address = Some(*address);
        Ok(())
    }

    pub fn listen(&self, id: i32, backlog_count: i32) -> Result {
        if let Some(remote) = self.existing(id)? {
            return remote.listen(backlog_count);
        }
        let mut sockets = self.sockets.lock();
        let socket = sockets.find(id)?;
        if socket.address.is_none() {
            return Err(SocketError::EINVAL);
        }
        socket.backlog_count = Some(backlog_count.max(1));
        Ok(())
    }

    /// Returns the ID of a new socket and the address of its peer.
    pub fn accept(&self, id: i32) -> Result<(i32, SocketAddress)> {
        let remote = match self.existing(id)? {
            Some(remote) => remote,
            None => self.wait_for_computer(id)?,
        };
        let (socket, address) = self.accept_from(&remote, id)?;
        Ok((self.create(Some(socket))?, address))
    }

    fn wait_for_computer(&self, id: i32) -> Result<Remote<'_>> {
        loop {
            if let Ok(Some(remote)) = self.fetch(id) {
                return Ok(remote);
            }
            {
                let mut sockets = self.sockets.lock();
                let socket = sockets.find(id).map_err(|_| SocketError::EINTR)?;
                if socket.backlog_count.is_none() {
                    return Err(SocketError::EINVAL);
                }
                let flags = socket.flags.unwrap_or_default();
                if flags.contains(StatusFlags::NON_BLOCKING) {
                    return Err(SocketError::EWOULDBLOCK);
                }
            }
            sleep(RETRY_INTERVAL);
        }
    }

    /// Accepts a connection. If the computer is gone, the socket gets a new counterpart later.
    #[doc(alias = "DoAccept")]
    fn accept_from<'a>(
        &'a self,
        remote: &Remote<'a>,
        id: i32,
    ) -> Result<(Remote<'a>, SocketAddress)> {
        match remote.accept() {
            Err(SocketError::ENETDOWN) => {}
            result => return result,
        }
        let result = remote.accept();
        let kept = {
            let mut sockets = self.sockets.lock();
            let socket = sockets.find(id)?;
            let kept = socket.remote.take_if(|kept| *kept == remote.id());
            if kept.is_some() {
                socket.primitive = None;
            }
            kept
        };
        drop(kept.map(|kept| self.service.take(kept)));
        result
    }

    pub fn fcntl(&self, id: i32, command: FcntlCommand, value: i32) -> Result<i32> {
        match self.existing(id)? {
            Some(remote) => remote.fcntl(command, value),
            None => self.sockets.lock().find(id)?.fcntl(command, value),
        }
    }

    pub fn shut_down(&self, id: i32, how: ShutdownType) -> Result {
        let remote = self.existing(id)?.ok_or(SocketError::ENOTCONN)?;
        remote.shut_down(how)
    }

    pub fn recv(&self, id: i32, data: &mut [u8], flags: MessageFlags) -> Result<usize> {
        let remote = self.fetch(id)?.ok_or(SocketError::ENOTCONN)?;
        remote.recv(data, flags)
    }

    pub fn send(&self, id: i32, data: &[u8], flags: MessageFlags) -> Result<usize> {
        let remote = self.fetch(id)?.ok_or(SocketError::ENOTCONN)?;
        remote.send(data, flags)
    }

    pub fn connect(&self, id: i32, address: &SocketAddress) -> Result {
        let remote = self.fetch(id)?.ok_or(SocketError::EADDRNOTAVAIL)?;
        remote.connect(address)
    }

    /// Returns the number of a socket on the computer, or `None` without a computer.
    fn primitive(&self, id: i32) -> Result<Option<i32>> {
        if let Some(primitive) = self.sockets.lock().find(id)?.primitive {
            return Ok(Some(primitive));
        }
        let Some(remote) = self.fetch(id)? else {
            return Ok(None);
        };
        let primitive = remote.primitive();
        let mut sockets = self.sockets.lock();
        let socket = sockets.find(id)?;
        if socket.remote == Some(remote.id()) {
            socket.primitive = primitive;
        }
        Ok(primitive)
    }

    pub fn select(
        &self,
        mut sets: [&mut SocketSet; 3],
        timeout: Option<TimeSpan>,
    ) -> Result<usize> {
        let mut primitives = [[0; SOCKET_COUNT_MAX]; 3];
        let mut counts = [0; 3];
        for (set, (primitives, count)) in sets.iter().zip(primitives.iter_mut().zip(&mut counts)) {
            for id in set.ids() {
                if let Some(primitive) = self.primitive(*id)? {
                    primitives[*count] = primitive;
                    *count += 1;
                }
            }
        }
        if counts == [0; 3] {
            return Err(SocketError::EINVAL);
        }

        let [read, write, exception] = &mut primitives;
        let lists = [
            &mut read[..counts[0]],
            &mut write[..counts[1]],
            &mut exception[..counts[2]],
        ];
        let ready = self.service.select(lists, timeout)?;
        let sockets = self.sockets.lock();
        for (set, primitives) in sets.iter_mut().zip(&primitives) {
            **set = SocketSet::new();
            // The rest of a list is zero.
            for primitive in primitives.iter().filter(|primitive| **primitive != 0) {
                let mut all = sockets.list.iter().flatten();
                if let Some(socket) = all.find(|it| it.primitive == Some(*primitive)) {
                    set.insert_id(socket.id);
                }
            }
        }
        Ok(ready)
    }
}
