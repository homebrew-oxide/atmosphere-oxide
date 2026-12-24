// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_tma::SOCKET_COUNT_MAX;

use crate::socket::Socket;

/// Sockets to wait for with [`Sockets::select`](crate::Sockets::select).
#[doc(alias = "FdSet")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SocketSet {
    ids: [i32; SOCKET_COUNT_MAX],
    count: usize,
}

impl SocketSet {
    #[doc(alias = "FdSetZero")]
    pub const fn new() -> Self {
        Self {
            ids: [0; _],
            count: 0,
        }
    }

    /// Adds a socket. Returns false if the set is full.
    #[doc(alias = "FdSetSet")]
    pub fn insert(&mut self, socket: &Socket<'_>) -> bool {
        self.contains(socket) || self.insert_id(socket.id())
    }

    pub(crate) fn insert_id(&mut self, id: i32) -> bool {
        let Some(place) = self.ids.get_mut(self.count) else {
            return false;
        };
        *place = id;
        self.count += 1;
        true
    }

    #[doc(alias = "FdSetClr")]
    pub fn remove(&mut self, socket: &Socket<'_>) {
        if let Some(index) = self.ids().iter().position(|id| *id == socket.id()) {
            self.ids[index..self.count].rotate_left(1);
            self.count -= 1;
        }
    }

    #[doc(alias = "FdSetIsSet")]
    pub fn contains(&self, socket: &Socket<'_>) -> bool {
        self.ids().contains(&socket.id())
    }

    pub const fn len(&self) -> usize {
        self.count
    }

    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub(crate) fn ids(&self) -> &[i32] {
        &self.ids[..self.count]
    }
}

impl Default for SocketSet {
    fn default() -> Self {
        Self::new()
    }
}
