// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Addresses, options and flags.

use core::net::{Ipv4Addr, SocketAddrV4};

use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

/// The number of sockets that one program can have.
#[doc(alias = "MaxSocketsPerClient")]
pub const MAX_SOCKETS: usize = 0x80;

crate::numbers! {
    /// The kind of an address.
    pub struct Family(u8) {
        UNSPECIFIED = 0,
        INET = 2,
        ROUTE = 17,
        LINK = 18,
        INET6 = 28,
        MAX = 42,
    }

    #[doc(alias = "Type")]
    pub struct SocketType(u32) {
        DEFAULT = 0,
        STREAM = 1,
        DATAGRAM = 2,
        RAW = 3,
        SEQUENCED_PACKET = 5,
    }

    pub struct Protocol(i32) {
        IP = 0,
        ICMP = 1,
        TCP = 6,
        UDP = 17,
        NONE = 59,
        UDP_LITE = 136,
        RAW = 255,
        MAX = 256,
    }

    /// The part of the system that knows a [`SocketOption`].
    pub struct Level(i32) {
        IP = 0,
        ICMP = 1,
        TCP = 6,
        UDP = 17,
        UDP_LITE = 136,
        SOCKET = 0xFFFF,
    }

    /// The prefix tells the [`Level`].
    #[doc(alias = "Option")]
    pub struct SocketOption(u32) {
        SO_DEBUG = 1 << 0,
        SO_ACCEPTCONN = 1 << 1,
        SO_REUSEADDR = 1 << 2,
        SO_KEEPALIVE = 1 << 3,
        SO_DONTROUTE = 1 << 4,
        SO_BROADCAST = 1 << 5,
        SO_USELOOPBACK = 1 << 6,
        SO_LINGER = 1 << 7,
        SO_OOBINLINE = 1 << 8,
        SO_REUSEPORT = 1 << 9,
        SO_SNDBUF = 0x1001,
        SO_RCVBUF = 0x1002,
        SO_SNDLOWAT = 0x1003,
        SO_RCVLOWAT = 0x1004,
        SO_SNDTIMEO = 0x1005,
        SO_RCVTIMEO = 0x1006,
        SO_ERROR = 0x1007,
        SO_TYPE = 0x1008,
        SO_LABEL = 0x1009,
        SO_PEERLABEL = 0x1010,
        SO_LISTENQLIMIT = 0x1011,
        SO_LISTENQLEN = 0x1012,
        SO_LISTENINCQLEN = 0x1013,
        SO_SETFIB = 0x1014,
        SO_USER_COOKIE = 0x1015,
        SO_PROTOCOL = 0x1016,
        SO_NN_SHUTDOWN_EXEMPT = 1 << 16,
        SO_VENDOR = 1 << 31,
        SO_NN_LINGER = Self::SO_VENDOR.0 | 0x01,
        IP_OPTIONS = 1,
        IP_HDRINCL = 2,
        IP_TOS = 3,
        IP_TTL = 4,
        IP_RECVOPTS = 5,
        IP_MULTICAST_IF = 9,
        IP_MULTICAST_TTL = 10,
        IP_MULTICAST_LOOP = 11,
        IP_ADD_MEMBERSHIP = 12,
        IP_DROP_MEMBERSHIP = 13,
        IP_MULTICAST_VIF = 14,
        IP_RSVP_ON = 15,
        IP_RSVP_OFF = 16,
        IP_RSVP_VIF_ON = 17,
        IP_RSVP_VIF_OFF = 18,
        IP_PORTRANGE = 19,
        IP_FAITH = 22,
        IP_ONESBCAST = 23,
        IP_BINDANY = 24,
        IP_RECVTTL = 65,
        IP_MINTTL = 66,
        IP_DONTFRAG = 67,
        IP_RECVTOS = 68,
        IP_ADD_SOURCE_MEMBERSHIP = 70,
        IP_DROP_SOURCE_MEMBERSHIP = 71,
        IP_BLOCK_SOURCE = 72,
        IP_UNBLOCK_SOURCE = 73,
        TCP_NODELAY = 1 << 0,
        TCP_MAXSEG = 1 << 1,
        TCP_NOPUSH = 1 << 2,
        TCP_NOOPT = 1 << 3,
        TCP_MD5SIG = 1 << 4,
        TCP_INFO = 1 << 5,
        TCP_CONGESTION = 1 << 6,
        TCP_KEEPINIT = 1 << 7,
        TCP_KEEPIDLE = 1 << 8,
        TCP_KEEPINTVL = 1 << 9,
        TCP_KEEPCNT = 1 << 10,
        TCP_VENDOR = Self::SO_VENDOR.0,
    }

    #[doc(alias = "ShutdownMethod")]
    pub struct Shutdown(u32) {
        READ = 0,
        WRITE = 1,
        BOTH = 2,
    }

    pub struct FcntlCommand(u32) {
        F_GETFL = 3,
        F_SETFL = 4,
    }
}

impl SocketType {
    /// Sets the flag `Sock_NonBlock`, so that functions of the socket never wait.
    #[doc(alias = "Sock_NonBlock")]
    pub const fn non_blocking(self) -> Self {
        Self(self.0 | 0x2000_0000)
    }
}

bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[doc(alias = "MsgFlag")]
    pub struct MessageFlags: i32 {
        const OUT_OF_BAND = 1 << 0;
        const PEEK = 1 << 1;
        const DONT_ROUTE = 1 << 2;
        const TRUNCATED = 1 << 4;
        const CONTROL_TRUNCATED = 1 << 5;
        const WAIT_ALL = 1 << 6;
        const DONT_WAIT = 1 << 7;
        const _ = !0;
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[doc(alias = "FcntlFlag")]
    pub struct FcntlFlags: u32 {
        const O_NONBLOCK = 1 << 11;
        const _ = !0;
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[doc(alias = "AddrInfoFlag")]
    pub struct AddressInfoFlags: u32 {
        const PASSIVE = 1 << 0;
        const CANONICAL_NAME = 1 << 1;
        const NUMERIC_HOST = 1 << 2;
        const NUMERIC_SERVICE = 1 << 3;
        const ADDRESS_CONFIGURED = 1 << 10;
        const _ = !0;
    }
}

/// An address of any family. [`Self::to_v4`] and `From` convert the ones of [`Family::INET`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "SockAddr")]
#[doc(alias = "SockAddrIn")]
pub struct Address {
    pub len: u8,
    pub family: Family,
    pub data: [u8; 14],
}

impl Address {
    #[doc(alias = "InetNtohs")]
    #[doc(alias = "InetNtohl")]
    pub const fn to_v4(&self) -> Option<SocketAddrV4> {
        if self.family.0 != Family::INET.0 {
            return None;
        }
        let [port_high, port_low, a, b, c, d, ..] = self.data;
        let port = u16::from_be_bytes([port_high, port_low]);
        Some(SocketAddrV4::new(Ipv4Addr::new(a, b, c, d), port))
    }
}

impl From<SocketAddrV4> for Address {
    fn from(address: SocketAddrV4) -> Self {
        let mut data = [0; 14];
        data[..2].copy_from_slice(&address.port().to_be_bytes());
        data[2..6].copy_from_slice(&address.ip().octets());
        Self {
            len: size_of::<Self>() as u8,
            family: Family::INET,
            data,
        }
    }
}

/// The value of [`SocketOption::SO_SNDTIMEO`] and [`SocketOption::SO_RCVTIMEO`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "TimeVal")]
pub struct Timeout {
    pub seconds: i64,
    pub microseconds: i64,
}

/// The value of [`SocketOption::SO_LINGER`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct Linger {
    pub is_on: i32,
    pub seconds: i32,
}

const _: () = {
    assert!(size_of::<Address>() == 16);
    assert!(size_of::<Timeout>() == 16);
    assert!(size_of::<Linger>() == 8);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_have_the_bytes_of_the_network() {
        let v4 = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 2), 20180);
        let address = Address::from(v4);
        assert_eq!(
            bytemuck::bytes_of(&address),
            [16, 2, 0x4E, 0xD4, 192, 168, 1, 2, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(address.to_v4(), Some(v4));
        assert_eq!(Address::default().to_v4(), None);
    }
}
