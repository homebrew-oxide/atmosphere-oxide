// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The two kinds of packets. Both have a header of the same size, and the signature tells them
//! apart.

use bytemuck::{Pod, Zeroable};

use crate::types::ChannelKey;

pub(crate) const HEADER_SIZE: usize = 0x20;

/// The largest body of a packet with data.
#[doc(alias = "PacketBodySizeMax")]
pub(crate) const MAX_BODY_SIZE: usize = 0x3E000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(transparent)]
pub(crate) struct PacketType(pub u16);

impl PacketType {
    pub const DATA: Self = Self(24);
    /// Says how much the other side may send.
    pub const MAX_DATA: Self = Self(25);
    /// Says that there is no such channel.
    pub const ERROR: Self = Self(26);
}

/// The header of a packet on a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct PacketHeader {
    pub signature: u32,
    /// The lower half of the position of the body in the stream.
    pub offset: u32,
    pub reserved: u32,
    pub body_size: u32,
    pub version: i16,
    pub packet_type: PacketType,
    pub channel: ChannelKey,
    /// The position up to which the sender of the packet has room for data.
    pub share: u64,
}

const _: () = assert!(size_of::<PacketHeader>() == HEADER_SIZE);

impl PacketHeader {
    #[doc(alias = "HtcGen2Signature")]
    pub const SIGNATURE: u32 = 0xA79F_3540;

    pub const fn data(
        channel: ChannelKey,
        version: i16,
        body_size: u32,
        share: u64,
        offset: u32,
    ) -> Self {
        Self {
            signature: Self::SIGNATURE,
            offset,
            reserved: 0,
            body_size,
            version,
            packet_type: PacketType::DATA,
            channel,
            share,
        }
    }

    #[doc(alias = "MakeMaxDataPacket")]
    pub const fn max_data(channel: ChannelKey, version: i16, share: u64) -> Self {
        Self {
            packet_type: PacketType::MAX_DATA,
            ..Self::data(channel, version, 0, share, 0)
        }
    }

    #[doc(alias = "MakeErrorPacket")]
    pub const fn error(channel: ChannelKey) -> Self {
        Self {
            packet_type: PacketType::ERROR,
            ..Self::data(channel, 0, 0, 0, 0)
        }
    }
}

#[doc(alias = "HtcctrlPacketType")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(transparent)]
pub(crate) struct ControlType(pub u16);

impl ControlType {
    pub const CONNECT_FROM_HOST: Self = Self(16);
    pub const CONNECT_FROM_TARGET: Self = Self(17);
    pub const READY_FROM_HOST: Self = Self(18);
    pub const READY_FROM_TARGET: Self = Self(19);
    pub const SUSPEND_FROM_HOST: Self = Self(20);
    pub const SUSPEND_FROM_TARGET: Self = Self(21);
    pub const RESUME_FROM_HOST: Self = Self(22);
    pub const RESUME_FROM_TARGET: Self = Self(23);
    pub const DISCONNECT_FROM_HOST: Self = Self(24);
    pub const DISCONNECT_FROM_TARGET: Self = Self(25);
    pub const BEACON_QUERY: Self = Self(28);
    pub const BEACON_RESPONSE: Self = Self(29);
    pub const INFORMATION_FROM_TARGET: Self = Self(33);
}

/// The header of a packet about the connection itself.
#[doc(alias = "HtcctrlPacketHeader")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct ControlHeader {
    pub signature: u32,
    pub sequence_id: u32,
    pub reserved: u32,
    pub body_size: u32,
    pub version: i16,
    pub packet_type: ControlType,
    pub channel: ChannelKey,
    pub share: u64,
}

const _: () = assert!(size_of::<ControlHeader>() == HEADER_SIZE);

impl ControlHeader {
    #[doc(alias = "HtcctrlSignature")]
    pub const SIGNATURE: u32 = 0x7882_5637;

    pub const VERSION: i16 = 1;

    #[doc(alias = "HtcctrlPacketBodySizeMax")]
    pub const MAX_BODY_SIZE: usize = 0x1000;

    pub fn new(packet_type: ControlType, sequence_id: u32, body_size: u32) -> Self {
        Self {
            signature: Self::SIGNATURE,
            sequence_id,
            body_size,
            version: Self::VERSION,
            packet_type,
            ..Self::zeroed()
        }
    }
}

const _: () = assert!(ControlHeader::MAX_BODY_SIZE <= MAX_BODY_SIZE);
