// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Types with the registers of a 64-bit processor state.

use core::mem::offset_of;

use bytemuck::{Pod, Zeroable};

/// The registers of a thread, which debuggers can read and write.
///
/// A 64-bit kernel uses this for 32-bit threads as well.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ThreadContext {
    pub r: [u64; 29],
    pub fp: u64,
    pub lr: u64,
    pub sp: u64,
    pub pc: u64,
    pub pstate: u32,
    pub padding: u32,
    pub v: [u128; 32],
    pub fpcr: u32,
    pub fpsr: u32,
    pub tpidr: u64,
}

const _: () = {
    assert!(size_of::<ThreadContext>() == 0x320);
    assert!(offset_of!(ThreadContext, v) == 0x110);
};

/// What a user mode exception handler gets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ExceptionInfo {
    pub r: [u64; 9],
    pub lr: u64,
    pub sp: u64,
    pub pc: u64,
    pub pstate: u32,
    pub afsr0: u32,
    pub afsr1: u32,
    pub esr: u32,
    pub far: u64,
}

const _: () = assert!(size_of::<ExceptionInfo>() == 0x78);

/// The memory of a process that the kernel knows about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ProcessLocalRegion {
    pub data: [u64; (0x1C0 - size_of::<ExceptionInfo>()) / 8],
    pub exception_info: ExceptionInfo,
    pub dying_message_region_address: u64,
    pub dying_message_region_size: u64,
    pub padding: [u64; 6],
}

const _: () = {
    assert!(size_of::<ProcessLocalRegion>() == 0x200);
    assert!(offset_of!(ProcessLocalRegion, dying_message_region_address) == 0x1C0);
};
