// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use bytemuck::{Pod, Zeroable};

/// Numbers with a request or an answer. Their meaning depends on the kind of the packet.
pub type Parameters = [i64; 5];

/// What a packet is for.
#[doc(alias = "PacketCategory")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(transparent)]
pub struct Category(pub i16);

impl Category {
    pub const REQUEST: Self = Self(0);
    pub const RESPONSE: Self = Self(1);
    pub const NOTIFICATION: Self = Self(2);
}

/// The start of a packet. The body comes after it.
#[doc(alias = "RpcPacket")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct Header {
    pub protocol: i16,
    pub version: i16,
    pub category: Category,
    #[doc(alias = "type")]
    pub kind: u16,
    pub body_size: i64,
    pub task_id: u32,
    pub reserved: u32,
    pub params: Parameters,
}

impl Header {
    pub const SIZE: usize = size_of::<Self>();
}

const _: () = {
    assert!(Header::SIZE == 0x40);
    assert!(core::mem::offset_of!(Header, body_size) == 0x8);
    assert!(core::mem::offset_of!(Header, task_id) == 0x10);
    assert!(core::mem::offset_of!(Header, params) == 0x18);
};
