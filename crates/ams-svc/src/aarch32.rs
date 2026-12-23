// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Types with the registers of a 32-bit processor state.

use core::mem::offset_of;

use bytemuck::{Pod, Zeroable};

/// The registers of a thread under a 32-bit kernel, which debuggers can read
/// and write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C, align(8))]
pub struct ThreadContext {
    pub r: [u32; 13],
    pub sp: u32,
    pub lr: u32,
    pub pc: u32,
    pub cpsr: u32,
    pub padding: u32,
    pub fpu_registers: [u64; 32],
    pub fpscr: u32,
    pub fpexc: u32,
    pub tpidr: u32,
}

const _: () = {
    assert!(size_of::<ThreadContext>() == 0x158);
    assert!(offset_of!(ThreadContext, fpu_registers) == 0x48);
};

/// The state of a 32-bit processor in [`ExceptionInfo::status`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct ExceptionInfoStatus32 {
    pub cpsr: u32,
    pub fsr: u32,
    pub far: u32,
    pub fpexc: u32,
    pub fpinst: u32,
    pub fpinst2: u32,
}

/// The state of a 64-bit processor in [`ExceptionInfo::status`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct ExceptionInfoStatus64 {
    pub pstate: u32,
    pub afsr0: u32,
    pub afsr1: u32,
    pub esr: u32,
    pub far: u32,
}

/// What a user mode exception handler gets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ExceptionInfo {
    pub r: [u32; 8],
    pub sp: u32,
    pub lr: u32,
    pub pc: u32,
    pub flags: u32,
    /// Holds an [`ExceptionInfoStatus32`] or an [`ExceptionInfoStatus64`],
    /// depending on the kernel.
    pub status: [u32; 6],
}

const _: () = assert!(size_of::<ExceptionInfo>() == 0x48);

impl ExceptionInfo {
    pub const fn status_32(&self) -> ExceptionInfoStatus32 {
        let [cpsr, fsr, far, fpexc, fpinst, fpinst2] = self.status;
        ExceptionInfoStatus32 {
            cpsr,
            fsr,
            far,
            fpexc,
            fpinst,
            fpinst2,
        }
    }

    pub const fn status_64(&self) -> ExceptionInfoStatus64 {
        let [pstate, afsr0, afsr1, esr, far, _] = self.status;
        ExceptionInfoStatus64 {
            pstate,
            afsr0,
            afsr1,
            esr,
            far,
        }
    }
}

impl From<ExceptionInfoStatus32> for [u32; 6] {
    fn from(status: ExceptionInfoStatus32) -> Self {
        [
            status.cpsr,
            status.fsr,
            status.far,
            status.fpexc,
            status.fpinst,
            status.fpinst2,
        ]
    }
}

impl From<ExceptionInfoStatus64> for [u32; 6] {
    fn from(status: ExceptionInfoStatus64) -> Self {
        [
            status.pstate,
            status.afsr0,
            status.afsr1,
            status.esr,
            status.far,
            0,
        ]
    }
}

/// The memory of a process that the kernel knows about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, align(8))]
pub struct ProcessLocalRegion {
    pub data: [u32; (0x1C0 - size_of::<ExceptionInfo>()) / 4],
    pub exception_info: ExceptionInfo,
    pub dying_message_region_address: u64,
    pub dying_message_region_size: u64,
    pub padding: [u64; 6],
}

const _: () = {
    assert!(size_of::<ProcessLocalRegion>() == 0x200);
    assert!(offset_of!(ProcessLocalRegion, dying_message_region_address) == 0x1C0);
};
