// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::mem::{offset_of, size_of};

use bytemuck::{Pod, Zeroable};

/// The report about a crash that is kept across the reboot.
///
/// The crashed process or the kernel fills it in, the secure monitor carries it
/// over and the boot loader shows it and stores it on the SD card.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct FatalErrorContext {
    pub magic: u32,
    pub error_desc: u32,
    pub program_id: u64,
    /// `x0` to `x28`.
    #[doc(alias = "gprs")]
    pub registers: [u64; FatalErrorContext::REGISTER_COUNT],
    pub fp: u64,
    pub lr: u64,
    pub sp: u64,
    pub pc: u64,
    pub module_base: u64,
    pub pstate: u32,
    pub afsr0: u32,
    pub afsr1: u32,
    pub esr: u32,
    pub far: u64,
    /// Usually the system tick at the time of the crash.
    pub report_identifier: u64,
    /// The number of valid entries in `stack_trace`.
    pub stack_trace_size: u64,
    /// The number of valid bytes in `stack_dump`.
    pub stack_dump_size: u64,
    pub stack_trace: [u64; FatalErrorContext::MAX_STACK_TRACE],
    pub stack_dump: [u8; FatalErrorContext::MAX_STACK_DUMP_SIZE],
    pub tls: [u8; FatalErrorContext::THREAD_LOCAL_SIZE],
}

impl FatalErrorContext {
    pub const MAX_STACK_TRACE: usize = 0x20;
    pub const MAX_STACK_DUMP_SIZE: usize = 0x100;
    pub const THREAD_LOCAL_SIZE: usize = 0x100;
    #[doc(alias = "NumGprs")]
    pub const REGISTER_COUNT: usize = 29;

    /// Accessing this address with [`Self::STD_ABORT_MAGIC_VALUE`] in a
    /// register is how `abort` reports itself.
    pub const STD_ABORT_MAGIC_ADDRESS: usize = 0x8;
    pub const STD_ABORT_MAGIC_VALUE: u64 = 0xA55A_F00D_DEAD_CAFE;

    pub const STD_ABORT_ERROR_DESC: u32 = 0xFFE;
    pub const STACK_OVERFLOW_ERROR_DESC: u32 = 0xFFD;
    pub const KERNEL_PANIC_DESC: u32 = 0xF00;
    pub const DATA_ABORT_ERROR_DESC: u32 = 0x101;

    pub const MAGIC: u32 = u32::from_le_bytes(*b"AFE2");

    /// Whether the memory holds a report at all.
    pub const fn is_valid(&self) -> bool {
        self.magic == Self::MAGIC
    }
}

const _: () = {
    assert!(size_of::<FatalErrorContext>() == 0x450);
    assert!(offset_of!(FatalErrorContext, registers) == 0x10);
    assert!(offset_of!(FatalErrorContext, pc) == 0x110);
    assert!(offset_of!(FatalErrorContext, pstate) == 0x120);
    assert!(offset_of!(FatalErrorContext, far) == 0x130);
    assert!(offset_of!(FatalErrorContext, stack_trace) == 0x150);
    assert!(offset_of!(FatalErrorContext, stack_dump) == 0x250);
    assert!(offset_of!(FatalErrorContext, tls) == 0x350);
};
