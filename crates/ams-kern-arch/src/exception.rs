// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the kernel keeps about a process that it has interrupted.

use ams_kern_core::address::ProcessAddress;
use ams_svc::lp64::LastThreadContext;
use bitflags::bitflags;

bitflags! {
    /// The state of a thread between the process and the kernel.
    #[doc(alias = "THREAD_EXCEPTION_FLAG")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct ThreadFlags: u8 {
        /// The thread is in a call that the process has made.
        const CALLING_SVC = 1 << 0;
        const IN_EXCEPTION_HANDLER = 1 << 1;
        /// The floating point registers were saved.
        const FPU_RESTORE_NEEDED = 1 << 2;
        const FPU_64_BIT = 1 << 3;
        /// The process handles an exception.
        #[doc(alias = "IS_IN_USERMODE_EXCEPTION_HANDLER")]
        const IN_USER_EXCEPTION_HANDLER = 1 << 4;
        const IN_CACHE_MAINTENANCE = 1 << 5;
        const IN_TLB_MAINTENANCE = 1 << 6;
        const HARDWARE_SINGLE_STEP = 1 << 7;
    }
}

/// The registers of a process, at the end of the kernel stack.
#[doc(alias = "KExceptionContext")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[repr(C, align(16))]
pub struct ExceptionContext {
    pub x: [u64; 31],
    pub sp: u64,
    pub pc: u64,
    pub psr: u32,
    /// Whether the process shall not repeat the call when it continues.
    pub write: u32,
    pub tpidr: u64,
    pub reserved: u64,
}

const _: () = {
    use core::mem::offset_of;
    assert!(size_of::<ExceptionContext>() == 0x120);
    assert!(offset_of!(ExceptionContext, sp) == 0xF8);
    assert!(offset_of!(ExceptionContext, pc) == 0x100);
    assert!(offset_of!(ExceptionContext, psr) == 0x108);
    assert!(offset_of!(ExceptionContext, tpidr) == 0x110);
};

impl ExceptionContext {
    /// The bits of `psr` that a process in the AArch64 state can see.
    #[doc(alias = "El0Aarch64PsrMask")]
    pub const PSR_MASK_64: u32 = 0xF000_0000;
    /// The bits of `psr` that a process in the AArch32 state can see.
    #[doc(alias = "El0Aarch32PsrMask")]
    pub const PSR_MASK_32: u32 = 0xFE0F_FE20;

    const PSR_AARCH32: u32 = 0x10;
    const PSR_THUMB: u32 = 0x20;

    /// Returns the registers with which a thread of a process starts.
    ///
    /// The process expects a random number in `x18` for its stacks.
    #[doc(alias = "SetupStackForUserModeThreadStarter")]
    pub fn for_thread(
        pc: ProcessAddress,
        sp: ProcessAddress,
        argument: u64,
        is_64_bit: bool,
        random: u64,
    ) -> Self {
        let sp = sp.align_down(16).get();
        let mut context = Self {
            pc: pc.align_down(2).get(),
            ..Self::default()
        };
        context.x[0] = argument;
        if is_64_bit {
            context.x[18] = random | 1;
            context.sp = sp;
        } else {
            context.x[13] = sp;
            context.psr = Self::PSR_AARCH32;
            if !pc.is_aligned(2) {
                context.psr |= Self::PSR_THUMB;
            }
        }
        context
    }

    pub const fn is_64_bit(&self) -> bool {
        self.psr & Self::PSR_AARCH32 == 0
    }

    pub const fn is_thumb(&self) -> bool {
        !self.is_64_bit() && self.psr & Self::PSR_THUMB != 0
    }

    #[doc(alias = "GetSvcThreadContext")]
    pub fn last_thread_context(&self) -> LastThreadContext {
        let (fp, sp, lr) = if self.is_64_bit() {
            (self.x[29], self.sp, self.x[30])
        } else {
            (self.x[11], self.x[13], self.x[14])
        };
        LastThreadContext {
            fp,
            sp,
            lr,
            pc: self.pc,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_start_in_the_state_of_the_process() {
        let (pc, sp) = (ProcessAddress::new(0x1001), ProcessAddress::new(0x8008));
        let context = ExceptionContext::for_thread(pc, sp, 7, true, 0x50);
        assert_eq!((context.pc, context.sp, context.psr), (0x1000, 0x8000, 0));
        assert_eq!((context.x[0], context.x[13], context.x[18]), (7, 0, 0x51));

        let context = ExceptionContext::for_thread(pc, sp, 7, false, 0x50);
        assert_eq!((context.pc, context.sp, context.psr), (0x1000, 0, 0x30));
        assert_eq!((context.x[13], context.x[18]), (0x8000, 0));
        assert!(context.is_thumb());
        assert_eq!(context.last_thread_context().sp, 0x8000);
    }
}
