// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the kernel does when it finds an error in itself.
//!
//! It leaves a report in the internal memory and restarts the console. Then the
//! secure monitor and the boot loader show the report.

use ams_common::{FatalErrorContext, RELEASE_VERSION};
use ams_kern_arch::exception::ExceptionContext;

/// Upstream leaves this in every byte that has no other value.
const UNUSED: u8 = 0xCC;

/// Describes the error from what the registers and the stack have. `read` returns
/// a word of the kernel's memory, or `None` for addresses without any.
fn describe(
    report: &mut FatalErrorContext,
    context: &ExceptionContext,
    read: impl Fn(u64) -> Option<u64>,
) {
    const FIRST_VERSION_BYTE: u8 = b'M';
    let [registers @ .., frame, return_address] = &context.x;
    report.magic = FatalErrorContext::MAGIC;
    report.error_desc = FatalErrorContext::KERNEL_PANIC_DESC;
    report.program_id = u64::from_le_bytes(*b"MESOSPHR");
    report.registers = *registers;
    report.fp = *frame;
    report.lr = *return_address;
    report.sp = context.sp;
    report.pc = context.pc;
    report.pstate = context.psr;
    report.afsr0 = u32::from_be_bytes([
        FIRST_VERSION_BYTE,
        RELEASE_VERSION.major,
        RELEASE_VERSION.minor,
        RELEASE_VERSION.micro,
    ]);

    report.stack_trace_size = 0;
    let mut frame = *frame;
    for entry in &mut report.stack_trace {
        let is_aligned = frame != 0 && frame.is_multiple_of(16);
        let words = is_aligned.then(|| (read(frame), read(frame + 8)));
        let Some((Some(next), Some(return_address))) = words else {
            break;
        };
        *entry = return_address;
        report.stack_trace_size += 1;
        frame = next;
    }

    report.stack_dump_size = 0;
    for (offset, bytes) in (0..).step_by(8).zip(report.stack_dump.as_chunks_mut().0) {
        let Some(word) = read(context.sp.wrapping_add(offset)) else {
            break;
        };
        *bytes = word.to_le_bytes();
        report.stack_dump_size += 8;
    }
}

#[cfg(any(target_os = "none", target_os = "horizon"))]
pub use console::panic;
#[cfg(any(target_os = "none", target_os = "horizon"))]
pub(crate) use console::stop;

#[cfg(any(target_os = "none", target_os = "horizon"))]
mod console {
    use core::arch::asm;
    use core::hint;
    use core::sync::atomic::AtomicUsize;
    use core::sync::atomic::Ordering::Relaxed;

    use ams_kern_arch::{cpu, timer};
    use ams_kern_base::secure_monitor::{self, ConfigItem};
    use ams_kern_core::address::{PhysicalAddress, VirtualAddress};
    use ams_kern_memory::layout::region::RegionType;
    use ams_util::KIB;

    use super::*;
    use crate::{kernel, memory, system_control};

    /// The part of the internal memory that is still there after a restart.
    struct InternalMemory(*mut u32);

    impl InternalMemory {
        /// The start in the memory that the kernel has mapped.
        const START: usize = 64 * KIB;
        const SIZE: usize = 256 * KIB - Self::START;
        const REPORT: usize = 0x2_E000;

        /// Returns `None` if the board has none.
        ///
        /// # Panics
        ///
        /// Panics before the kernel has its layout.
        fn find() -> Option<Self> {
            let regions = &memory::get().layout().physical_regions;
            let memory = regions.find_type(RegionType::LEGACY_LPS_IRAM)?.pair?;
            let start = memory as usize + Self::START;
            Some(Self(core::ptr::with_exposed_provenance_mut(start)))
        }

        fn write(&self, offset: usize, words: impl Iterator<Item = u32>) {
            for (index, word) in (offset / size_of::<u32>()..).zip(words) {
                assert!(index < Self::SIZE / size_of::<u32>());
                // SAFETY: The kernel has mapped all of this memory.
                let place = unsafe { self.0.add(index) };
                // SAFETY: The place is mapped, and nothing else uses the memory now.
                unsafe { place.write_volatile(word) };
            }
        }
    }

    /// Stops the console because of a Rust panic. The handler for exceptions gets
    /// the registers of the caller from this, and a stack that still has space.
    #[doc(alias = "Panic")]
    pub fn panic() -> ! {
        // SAFETY: The handler for this exception never returns.
        unsafe { asm!("brk #0", "b .", options(noreturn, nostack)) };
    }

    fn write_report(context: &ExceptionContext) {
        const PAYLOAD_SIZE: usize = 0x2_4000;
        const NUM_WORDS: usize = size_of::<FatalErrorContext>() / size_of::<u32>();

        let memory = memory::get();
        let Some(internal) = InternalMemory::find() else {
            return;
        };
        let mut report: FatalErrorContext = bytemuck::Zeroable::zeroed();
        bytemuck::bytes_of_mut(&mut report).fill(UNUSED);
        describe(&mut report, context, |address| {
            cpu::read_kernel_memory(VirtualAddress::new(address))
        });
        let registers = cpu::exception_registers();
        report.esr = registers.esr as u32;
        report.far = registers.far;
        report.afsr1 = kernel::target_firmware().raw();
        report.report_identifier = timer::tick() as u64;
        let code = memory
            .layout()
            .virtual_regions
            .extents(RegionType::KERNEL_CODE);
        report.module_base = code.start;
        let words: &[u32; NUM_WORDS] = bytemuck::cast_ref(&report);
        internal.write(InternalMemory::REPORT, words.iter().copied());

        let payload = secure_monitor::config(ConfigItem::ExospherePayloadAddress);
        let payload = payload.map(PhysicalAddress::new);
        let linear = memory.linear();
        if let Some(payload) = payload.filter(|&start| linear.contains(start, PAYLOAD_SIZE)) {
            let words = linear.words(payload, PAYLOAD_SIZE / size_of::<u32>());
            internal.write(0, words.iter().map(|word| word.load(Relaxed)));
        }
    }

    /// Restarts the console and shows the registers of an error.
    #[doc(alias = "StopSystem")]
    pub(crate) fn stop(context: &ExceptionContext) -> ! {
        /// The value for [`ConfigItem::ExosphereNeedsReboot`] that starts the boot
        /// loader with a report.
        #[doc(alias = "UserRebootType_ToFatalError")]
        const TO_FATAL_ERROR: u64 = 3;
        const PANIC_COLOR: u32 = 0xF00;
        const NOBODY: usize = usize::MAX;
        static OWNER: AtomicUsize = AtomicUsize::new(NOBODY);

        let core = cpu::current_core().index();
        match OWNER.compare_exchange(NOBODY, core, Relaxed, Relaxed) {
            Ok(_) => write_report(context),
            // The report was the reason for this error, so there is none.
            Err(owner) if owner == core => {}
            Err(_) => loop {
                hint::spin_loop();
            },
        }
        // There is nothing left to do if the monitor refuses this.
        let _ = secure_monitor::set_config(ConfigItem::ExosphereNeedsReboot, TO_FATAL_ERROR);
        if system_control::shows_panic() {
            secure_monitor::show_error(PANIC_COLOR);
        }
        loop {
            hint::spin_loop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STACK: u64 = 0xFFFF_FF90_0000_1000;

    fn report(context: &ExceptionContext, stack: &[u64]) -> FatalErrorContext {
        let mut report: FatalErrorContext = bytemuck::Zeroable::zeroed();
        bytemuck::bytes_of_mut(&mut report).fill(UNUSED);
        describe(&mut report, context, |address| {
            assert!(address.is_multiple_of(8));
            let index = address.checked_sub(STACK)? / 8;
            stack.get(index as usize).copied()
        });
        report
    }

    #[test]
    fn a_report_has_the_registers_and_the_callers() {
        let mut stack = [0; 40];
        stack[4..6].copy_from_slice(&[STACK + 0x40, 0xA]);
        stack[8..10].copy_from_slice(&[STACK + 0x48, 0xB]);
        let mut context = ExceptionContext::EMPTY;
        context.x = core::array::from_fn(|index| index as u64);
        context.x[29] = STACK + 0x20;
        (context.sp, context.pc, context.psr) = (STACK + 0x10, 0x1234, 0x3C5);
        let first = report(&context, &stack);
        assert!(first.is_valid());
        assert_eq!(&first.program_id.to_le_bytes(), b"MESOSPHR");
        assert_eq!((first.registers[28], first.lr), (28, 30));
        assert_eq!((first.fp, first.sp), (STACK + 0x20, STACK + 0x10));
        assert_eq!((first.pc, first.pstate), (0x1234, 0x3C5));
        assert_eq!(first.afsr0 >> 24, u32::from(b'M'));
        // The third frame is not aligned.
        assert_eq!(first.stack_trace_size, 2);
        assert_eq!(first.stack_trace[..2], [0xA, 0xB]);
        assert_eq!(first.stack_dump_size, 0x100);
        assert_eq!(first.stack_dump[0x18], 0xA);
        assert_eq!(first.tls, [UNUSED; 0x100]);

        // A chain of frames can be endless, and a stack can end early.
        stack[8] = STACK + 0x20;
        context.sp = STACK + 0x100;
        let second = report(&context, &stack);
        assert_eq!(second.stack_trace_size, 32);
        assert_eq!(second.stack_dump_size, 0x40);
        (context.sp, context.x[29]) = (0, 0);
        let third = report(&context, &stack);
        assert_eq!((third.stack_trace_size, third.stack_dump_size), (0, 0));
    }
}
