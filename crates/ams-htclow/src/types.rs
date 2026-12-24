// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cmp::Ordering;

use bytemuck::{Pod, Zeroable};

use crate::packet::{MAX_BODY_SIZE, PacketHeader};

/// The version of the protocol that both sides must speak.
#[doc(alias = "ProtocolVersion")]
pub const PROTOCOL_VERSION: i16 = 5;

/// The part of the system that a channel belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct ModuleId(pub u8);

impl ModuleId {
    #[doc(alias = "Unknown")]
    pub const UNKNOWN: Self = Self(0);
    /// Files on the computer.
    #[doc(alias = "Htcfs")]
    pub const HTCFS: Self = Self(1);
    /// Environment variables, commands and the state of the console.
    #[doc(alias = "Htcmisc")]
    pub const HTCMISC: Self = Self(3);
    /// Sockets on the computer.
    #[doc(alias = "Htcs")]
    pub const HTCS: Self = Self(4);
}

/// Names a channel.
#[doc(alias = "ChannelInternalType")]
#[doc(alias = "ChannelType")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Pod, Zeroable)]
#[repr(C)]
pub struct ChannelKey {
    pub channel: u16,
    pub reserved: i8,
    pub module: ModuleId,
}

const _: () = assert!(size_of::<ChannelKey>() == 4);

impl ChannelKey {
    #[doc(alias = "ConvertChannelType")]
    pub const fn new(module: ModuleId, channel: u16) -> Self {
        Self {
            channel,
            reserved: 0,
            module,
        }
    }
}

impl Ord for ChannelKey {
    fn cmp(&self, other: &Self) -> Ordering {
        let key = |channel: &Self| (channel.module, channel.reserved, channel.channel);
        key(self).cmp(&key(other))
    }
}

impl PartialOrd for ChannelKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelState {
    /// The computer is there, and [`Channel::connect`](crate::Channel::connect) can start.
    Connectable = 0,
    /// There is no computer.
    Unconnectable = 1,
    Connected = 2,
    /// The channel was connected once, or the computer does not support it. Only a new channel can
    /// connect again.
    Disconnected = 3,
}

impl ChannelState {
    #[doc(alias = "IsStateTransitionAllowed")]
    pub const fn can_become(self, next: Self) -> bool {
        match self {
            Self::Connectable => !matches!(next, Self::Connectable),
            Self::Unconnectable => matches!(next, Self::Connectable | Self::Disconnected),
            Self::Connected | Self::Disconnected => matches!(next, Self::Disconnected),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelConfig {
    /// Each side only sends what the other one has room for.
    pub flow_control: bool,
    /// Tells the computer the size of the receive buffer when the channel connects.
    pub handshake: bool,
    /// How much this side may send without a handshake.
    pub initial_counter_max_data: u64,
    pub max_packet_size: usize,
}

impl ChannelConfig {
    /// For streams in both directions.
    #[doc(alias = "DefaultChannelConfig")]
    pub const DEFAULT: Self = Self {
        flow_control: true,
        handshake: true,
        initial_counter_max_data: 0,
        max_packet_size: 0xE000 + size_of::<PacketHeader>(),
    };

    /// For one block of a known size, for which the receiver has a buffer.
    ///
    /// If the buffer of [`Manager::open`](crate::Manager::open) is smaller than the block, no
    /// channel gets anything while it is full. So the receiver must read all the time.
    #[doc(alias = "BulkReceiveConfig")]
    #[doc(alias = "BulkSendConfig")]
    pub const BULK: Self = Self {
        flow_control: false,
        handshake: false,
        initial_counter_max_data: 0,
        max_packet_size: MAX_BODY_SIZE,
    };
}

impl Default for ChannelConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DriverType {
    #[default]
    Unknown = 0,
    Debug = 1,
    Socket = 2,
    Usb = 3,
    HostBridge = 4,
    PlainChannel = 5,
}

impl DriverType {
    /// Returns what the computer sees as the kind of connection.
    #[doc(alias = "GetConnectionType")]
    pub const fn connection_name(self) -> &'static str {
        match self {
            Self::Socket => "TCP",
            Self::Usb => "USB-gen2",
            Self::PlainChannel => "HBPC-gen2",
            Self::Unknown | Self::Debug | Self::HostBridge => "Unknown",
        }
    }
}

/// How long [`Channel::receive`](crate::Channel::receive) waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiveOption {
    NonBlocking = 0,
    /// Waits for at least one byte.
    #[doc(alias = "ReceiveAnyData")]
    Any = 1,
    /// Waits until the buffer is full.
    #[doc(alias = "ReceiveAllData")]
    All = 2,
}
