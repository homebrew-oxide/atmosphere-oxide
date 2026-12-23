// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Types for callers with 64-bit pointers.

use core::mem::offset_of;

use bytemuck::{Pod, Zeroable};

use crate::debug::{self, DebugInfo};
use crate::{DebugEvent, PhysicalAddress};

pub use crate::types::{CreateProcessParameter, MemoryInfo};

/// Where a thread was when it last ran.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct LastThreadContext {
    pub fp: u64,
    pub sp: u64,
    pub lr: u64,
    pub pc: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct PhysicalMemoryInfo {
    pub physical_address: PhysicalAddress,
    pub virtual_address: u64,
    pub size: u64,
}

/// The registers for `CallSecureMonitor`, both on entry and on return.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct SecureMonitorArguments {
    pub r: [u64; 8],
}

const _: () = {
    assert!(size_of::<LastThreadContext>() == 0x20);
    assert!(size_of::<PhysicalMemoryInfo>() == 0x18);
    assert!(size_of::<SecureMonitorArguments>() == 0x40);
};

/// The result of `GetDebugEvent`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, align(8))]
pub struct DebugEventInfo {
    pub kind: DebugEvent,
    pub flags: u32,
    pub thread_id: u64,
    info: [u32; 12],
}

const _: () = {
    assert!(size_of::<DebugEventInfo>() == 0x40);
    assert!(offset_of!(DebugEventInfo, info) == 0x10);
};

impl DebugEventInfo {
    pub fn new(flags: u32, thread_id: u64, info: DebugInfo) -> Self {
        let mut words = [0; 12];
        debug::encode(info, &mut words, 8);
        Self {
            kind: info.kind(),
            flags,
            thread_id,
            info: words,
        }
    }

    /// Returns the details, or `None` if the kind is not known.
    pub fn info(&self) -> Option<DebugInfo> {
        debug::decode(self.kind, &self.info, 8)
    }
}
