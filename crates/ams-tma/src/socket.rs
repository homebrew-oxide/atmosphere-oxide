// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_sf::values;
use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

/// How many sessions a program can use for its sockets.
#[doc(alias = "SessionCountMax")]
pub const SESSION_COUNT_MAX: usize = 0x10;

/// How many sockets a program can have.
#[doc(alias = "SocketCountMax")]
#[doc(alias = "FdSetSize")]
pub const SOCKET_COUNT_MAX: usize = 40;

/// The size of a [`Name`].
#[doc(alias = "PeerNameBufferLength")]
#[doc(alias = "PortNameBufferLength")]
pub const NAME_SIZE: usize = 32;

/// The name of a computer or of a port. Zeros fill the rest.
///
/// Messages can have any bytes here, even without a zero at the end.
#[doc(alias = "HtcsPeerName")]
#[doc(alias = "HtcsPortName")]
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct Name(pub [u8; NAME_SIZE]);

impl Name {
    /// Any computer. There can only be one.
    #[doc(alias = "GetPeerNameAny")]
    pub const ANY: Self = Self::new("");

    /// The computer that is connected.
    #[doc(alias = "GetDefaultHostName")]
    pub const DEFAULT_HOST: Self = Self::ANY;

    /// Copies a name, and cuts it after 31 bytes.
    pub const fn new(name: &str) -> Self {
        let name = name.as_bytes();
        let mut bytes = [0; NAME_SIZE];
        let mut index = 0;
        while index < name.len() && index < NAME_SIZE - 1 {
            bytes[index] = name[index];
            index += 1;
        }
        Self(bytes)
    }

    /// Returns whether there is a zero at the end.
    #[doc(alias = "IsValidName")]
    pub fn is_valid(&self) -> bool {
        self.0.contains(&0)
    }

    /// Returns the bytes before the first zero.
    pub fn as_bytes(&self) -> &[u8] {
        self.0.split(|byte| *byte == 0).next().unwrap_or_default()
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\"", self.as_bytes().escape_ascii())
    }
}

/// A port of a computer or of the console.
#[doc(alias = "SockAddrHtcs")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
#[repr(C)]
pub struct SocketAddress {
    pub family: u16,
    pub peer_name: Name,
    pub port_name: Name,
}

const _: () = assert!(size_of::<SocketAddress>() == 0x42);

impl SocketAddress {
    /// The only family.
    #[doc(alias = "HTCS_AF_HTCS")]
    pub const FAMILY: u16 = 0;

    pub const fn new(peer_name: Name, port_name: Name) -> Self {
        Self {
            family: Self::FAMILY,
            peer_name,
            port_name,
        }
    }
}

macro_rules! numbers {
    ($($(#[$meta:meta])* $type:ident { $($(#[$constant_meta:meta])* $name:ident = $value:expr,)* })*) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
        #[repr(transparent)]
        pub struct $type(pub i32);

        impl $type {
            $($(#[$constant_meta])* pub const $name: Self = Self($value);)*
        }
    )*};
}

numbers! {
    /// Why a call failed. The computer sends numbers too, so it can be any.
    SocketError {
        #[doc(alias = "HTCS_ENONE")]
        NONE = 0,
        #[doc(alias = "HTCS_EACCES")]
        EACCES = 2,
        #[doc(alias = "HTCS_EADDRINUSE")]
        EADDRINUSE = 3,
        #[doc(alias = "HTCS_EADDRNOTAVAIL")]
        EADDRNOTAVAIL = 4,
        #[doc(alias = "HTCS_EAGAIN")]
        EAGAIN = 6,
        #[doc(alias = "HTCS_EALREADY")]
        EALREADY = 7,
        #[doc(alias = "HTCS_EBADF")]
        EBADF = 8,
        #[doc(alias = "HTCS_EBUSY")]
        EBUSY = 10,
        #[doc(alias = "HTCS_ECONNABORTED")]
        ECONNABORTED = 13,
        #[doc(alias = "HTCS_ECONNREFUSED")]
        ECONNREFUSED = 14,
        #[doc(alias = "HTCS_ECONNRESET")]
        ECONNRESET = 15,
        #[doc(alias = "HTCS_EDESTADDRREQ")]
        EDESTADDRREQ = 17,
        #[doc(alias = "HTCS_EFAULT")]
        EFAULT = 21,
        #[doc(alias = "HTCS_EINPROGRESS")]
        EINPROGRESS = 26,
        #[doc(alias = "HTCS_EINTR")]
        EINTR = 27,
        #[doc(alias = "HTCS_EINVAL")]
        EINVAL = 28,
        #[doc(alias = "HTCS_EIO")]
        EIO = 29,
        #[doc(alias = "HTCS_EISCONN")]
        EISCONN = 30,
        #[doc(alias = "HTCS_EMFILE")]
        EMFILE = 33,
        #[doc(alias = "HTCS_EMSGSIZE")]
        EMSGSIZE = 35,
        #[doc(alias = "HTCS_ENETDOWN")]
        ENETDOWN = 38,
        #[doc(alias = "HTCS_ENETRESET")]
        ENETRESET = 39,
        #[doc(alias = "HTCS_ENOBUFS")]
        ENOBUFS = 42,
        #[doc(alias = "HTCS_ENOMEM")]
        ENOMEM = 49,
        #[doc(alias = "HTCS_ENOTCONN")]
        ENOTCONN = 56,
        #[doc(alias = "HTCS_ETIMEDOUT")]
        ETIMEDOUT = 76,
        #[doc(alias = "HTCS_EUNKNOWN")]
        EUNKNOWN = 79,
        #[doc(alias = "HTCS_EWOULDBLOCK")]
        EWOULDBLOCK = Self::EAGAIN.0,
    }

    /// Which directions of a connection end.
    ShutdownType {
        #[doc(alias = "HTCS_SHUT_RD")]
        READ = 0,
        #[doc(alias = "HTCS_SHUT_WR")]
        WRITE = 1,
        #[doc(alias = "HTCS_SHUT_RDWR")]
        BOTH = 2,
    }

    /// What to do with the [`StatusFlags`] of a socket.
    #[doc(alias = "FcntlOperation")]
    FcntlCommand {
        #[doc(alias = "HTCS_F_GETFL")]
        GET_FLAGS = 3,
        #[doc(alias = "HTCS_F_SETFL")]
        SET_FLAGS = 4,
    }
}

bitflags! {
    /// How to receive.
    #[doc(alias = "MessageFlag")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct MessageFlags: i32 {
        /// Leave the data in the socket.
        #[doc(alias = "HTCS_MSG_PEEK")]
        const PEEK = 1;
        /// Wait until the buffer is full.
        #[doc(alias = "HTCS_MSG_WAITALL")]
        const WAIT_ALL = 2;
        const _ = !0;
    }

    /// What [`FcntlCommand`] reads and changes.
    #[doc(alias = "FcntlFlag")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct StatusFlags: i32 {
        /// Calls fail instead of waiting.
        #[doc(alias = "HTCS_O_NONBLOCK")]
        const NON_BLOCKING = 4;
        const _ = !0;
    }
}

values!(
    Name,
    SocketAddress,
    SocketError,
    ShutdownType,
    FcntlCommand,
    MessageFlags,
    StatusFlags,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(Name::ANY.as_bytes(), b"");
        let name = Name::new("0123456789012345678901234567890123456789");
        assert_eq!(name.as_bytes(), b"0123456789012345678901234567890");
        assert!(name.is_valid() && !Name([b'a'; NAME_SIZE]).is_valid());
        assert_eq!(Name([b'a'; NAME_SIZE]).as_bytes().len(), NAME_SIZE);
    }
}
