// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the kernel keeps about a process that it has interrupted.

use ams_kern_core::address::ProcessAddress;
use ams_svc::aarch64::ThreadContext;
use ams_svc::lp64::LastThreadContext;
use bitflags::bitflags;

use crate::context::FpuRegisters;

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

/// What the processor says about an exception.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExceptionRegisters {
    /// The syndrome.
    pub esr: u64,
    /// The address of the access.
    pub far: u64,
    pub afsr0: u64,
    pub afsr1: u64,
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
    pub const EMPTY: Self = Self {
        x: [0; 31],
        sp: 0,
        pc: 0,
        psr: 0,
        write: 0,
        tpidr: 0,
        reserved: 0,
    };

    /// The bits of `psr` that a process in the AArch64 state can see.
    #[doc(alias = "El0Aarch64PsrMask")]
    pub const PSR_MASK_64: u32 = 0xF000_0000;
    /// The bits of `psr` that a process in the AArch32 state can see.
    #[doc(alias = "El0Aarch32PsrMask")]
    pub const PSR_MASK_32: u32 = 0xFE0F_FE20;

    pub const PSR_AARCH32: u32 = 0x10;
    const PSR_THUMB: u32 = 0x20;
    /// Lets the process run one instruction before the next software step.
    pub const PSR_STEP: u32 = 1 << 21;

    /// Returns the registers with which a thread of a process starts.
    ///
    /// The process expects a random number in `x18` for its stacks.
    #[doc(alias = "SetupStackForUserModeThreadStarter")]
    pub fn for_thread(
        pc: ProcessAddress,
        sp: ProcessAddress,
        arguments: [u64; 2],
        is_64_bit: bool,
        random: u64,
    ) -> Self {
        let sp = sp.align_down(16).get();
        let mut context = Self {
            pc: pc.align_down(2).get(),
            ..Self::default()
        };
        context.x[..2].copy_from_slice(&arguments);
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

    /// Returns what a debugger sees of a thread that does not run.
    ///
    /// During a supervisor call, a process only knows that the registers are the
    /// same afterwards which the C ABI preserves, and a debugger gets no others.
    #[doc(alias = "GetUserContext")]
    pub fn debug_context(&self, flags: ThreadFlags, fpu: &FpuRegisters) -> ThreadContext {
        let is_call = flags.contains(ThreadFlags::CALLING_SVC);
        // The call has not returned yet, so the thread is still at its instruction.
        let is_at_call = is_call && self.write == 0;
        let has_all_fpu = !is_call || flags.contains(ThreadFlags::IN_USER_EXCEPTION_HANDLER);
        let mut out = ThreadContext {
            pc: self.pc,
            tpidr: self.tpidr,
            fpcr: fpu.fpcr,
            fpsr: fpu.fpsr,
            ..Default::default()
        };
        let fpu_registers = if self.is_64_bit() {
            out.fp = self.x[29];
            out.lr = self.x[30];
            out.sp = self.sp;
            out.pstate = self.psr & Self::PSR_MASK_64;
            let first = if is_call { 19 } else { 0 };
            out.r[first..].copy_from_slice(&self.x[first..29]);
            if is_at_call {
                out.pc -= 4;
            }
            if has_all_fpu { 0..32 } else { 8..16 }
        } else {
            out.pc &= u64::from(u32::MAX);
            out.tpidr &= u64::from(u32::MAX);
            out.pstate = self.psr & Self::PSR_MASK_32;
            for (out, value) in out.r.iter_mut().zip(&self.x[..15]) {
                *out = value & u64::from(u32::MAX);
            }
            if is_at_call {
                out.pc -= if self.is_thumb() { 2 } else { 4 };
            }
            if has_all_fpu { 0..16 } else { 4..8 }
        };
        out.v[fpu_registers.clone()].copy_from_slice(&fpu.v[fpu_registers]);
        out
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
        let context = ExceptionContext::for_thread(pc, sp, [7, 0], true, 0x50);
        assert_eq!((context.pc, context.sp, context.psr), (0x1000, 0x8000, 0));
        assert_eq!((context.x[0], context.x[13], context.x[18]), (7, 0, 0x51));

        let context = ExceptionContext::for_thread(pc, sp, [7, 0], false, 0x50);
        assert_eq!((context.pc, context.sp, context.psr), (0x1000, 0, 0x30));
        assert_eq!((context.x[13], context.x[18]), (0x8000, 0));
        assert!(context.is_thumb());
        assert_eq!(context.last_thread_context().sp, 0x8000);
    }

    #[test]
    fn debuggers_only_see_preserved_registers_during_a_call() {
        let fpu = FpuRegisters {
            v: core::array::from_fn(|index| index as u128 + 100),
            fpcr: 1,
            fpsr: 2,
        };
        let mut frame = ExceptionContext {
            x: core::array::from_fn(|index| index as u64 + 1),
            pc: 0x1004,
            psr: 0x8020_0000,
            ..ExceptionContext::EMPTY
        };
        let context = frame.debug_context(ThreadFlags::CALLING_SVC, &fpu);
        assert_eq!((context.r[18], context.r[19], context.fp), (0, 20, 30));
        assert_eq!((context.pc, context.pstate), (0x1000, 0x8000_0000));
        assert_eq!(
            context.v[7..17],
            [0, 108, 109, 110, 111, 112, 113, 114, 115, 0]
        );

        frame.write = 1;
        let handler = ThreadFlags::CALLING_SVC | ThreadFlags::IN_USER_EXCEPTION_HANDLER;
        let context = frame.debug_context(handler, &fpu);
        assert_eq!((context.pc, context.v[31]), (0x1004, 131));
        assert_eq!(frame.debug_context(ThreadFlags::empty(), &fpu).r[0], 1);

        frame.psr = 0x30;
        frame.write = 0;
        let context = frame.debug_context(ThreadFlags::CALLING_SVC, &fpu);
        assert_eq!((context.pc, context.r[14], context.r[15]), (0x1002, 15, 0));
        assert_eq!(context.v[3..9], [0, 104, 105, 106, 107, 0]);
    }
}
