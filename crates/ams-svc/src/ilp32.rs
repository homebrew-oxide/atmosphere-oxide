// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Types for callers with 32-bit pointers.

use core::mem::offset_of;

use bytemuck::{Pod, Zeroable};

use crate::debug::{self, DebugInfo};
use crate::{DebugEvent, PhysicalAddress};

pub use crate::types::{CreateProcessParameter, MemoryInfo};

/// Where a thread was when it last ran.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct LastThreadContext {
    pub fp: u32,
    pub sp: u32,
    pub lr: u32,
    pub pc: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct PhysicalMemoryInfo {
    pub physical_address: PhysicalAddress,
    pub virtual_address: u32,
    pub size: u32,
}

/// The registers for `CallSecureMonitor`, both on entry and on return.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct SecureMonitorArguments {
    pub r: [u32; 8],
}

const _: () = {
    assert!(size_of::<LastThreadContext>() == 0x10);
    assert!(size_of::<PhysicalMemoryInfo>() == 0x10);
    assert!(size_of::<SecureMonitorArguments>() == 0x20);
};

/// The result of `GetDebugEvent`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, align(8))]
pub struct DebugEventInfo {
    pub kind: DebugEvent,
    pub flags: u32,
    pub thread_id: u64,
    info: [u32; 10],
}

const _: () = {
    assert!(size_of::<DebugEventInfo>() == 0x38);
    assert!(offset_of!(DebugEventInfo, info) == 0x10);
};

impl DebugEventInfo {
    pub fn new(flags: u32, thread_id: u64, info: DebugInfo) -> Self {
        let mut words = [0; 10];
        debug::encode(info, &mut words, 4);
        Self {
            kind: info.kind(),
            flags,
            thread_id,
            info: words,
        }
    }

    /// Returns the details, or `None` if the kind is not known.
    pub fn info(&self) -> Option<DebugInfo> {
        debug::decode(self.kind, &self.info, 4)
    }
}
