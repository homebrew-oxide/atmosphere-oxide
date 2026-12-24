// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The current core: interrupts, barriers, caches and the TLB.

use core::arch::asm;
use core::marker::PhantomData;

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress, VirtualAddress};
use ams_kern_core::cpu::{CoreId, NUM_CORES};

use super::context::ThreadContext;
use super::registers::{read_register, write_register};
use crate::exception::ExceptionRegisters;

pub const DATA_CACHE_LINE_SIZE: usize = 0x40;
pub const INSTRUCTION_CACHE_LINE_SIZE: usize = 0x40;

/// Returns the core that runs this. Without a guard that keeps the thread there,
/// the result can be outdated at once.
#[doc(alias = "GetCurrentCoreId")]
pub fn current_core() -> CoreId {
    let core = read_register!(mpidr_el1) as usize % NUM_CORES;
    CoreId::new(core).expect("the number is small enough")
}

/// Returns the context of the running thread.
#[doc(alias = "GetCurrentThreadPointerValue")]
pub fn thread_pointer() -> *const ThreadContext {
    core::ptr::with_exposed_provenance(read_register!(tpidr_el1) as usize)
}

/// Sets what [`thread_pointer`] returns until the next switch.
///
/// # Safety
///
/// `context` must belong to the thread that runs on this core, and be valid until
/// the next switch.
pub unsafe fn set_thread_pointer(context: *const ThreadContext) {
    // SAFETY: Only the kernel uses this register, as the caller expects.
    unsafe { write_register!(tpidr_el1, context.expose_provenance()) };
}

/// Returns whether the current thread stops because of an error. The kernel
/// never continues after one.
pub fn is_panicking() -> bool {
    false
}

/// Keeps interrupts away from the current core.
///
/// The guards must be dropped in the opposite order in which they were made.
#[doc(alias = "KScopedInterruptDisable")]
#[derive(Debug)]
#[must_use = "interrupts are enabled again when this is dropped"]
pub struct InterruptGuard {
    old: u64,
    not_send: PhantomData<*const ()>,
}

const INTERRUPTS_MASKED: u64 = 1 << 7;

pub fn disable_interrupts() -> InterruptGuard {
    let old = read_register!(daif);
    // SAFETY: Code never relies on being interrupted.
    unsafe { asm!("msr daifset, #2", options(nostack, preserves_flags)) };
    InterruptGuard {
        old,
        not_send: PhantomData,
    }
}

#[doc(alias = "AreInterruptsEnabled")]
pub fn are_interrupts_enabled() -> bool {
    read_register!(daif) & INTERRUPTS_MASKED == 0
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        if self.old & INTERRUPTS_MASKED == 0 {
            // SAFETY: Interrupts were enabled when the guard was made.
            unsafe { enable_interrupts() };
        }
    }
}

/// # Safety
///
/// No [`InterruptGuard`] of this core may be in use, and no code may expect that
/// it is not interrupted.
pub unsafe fn enable_interrupts() {
    // SAFETY: The caller expects interrupts.
    unsafe { asm!("msr daifclr, #2", options(nostack, preserves_flags)) };
}

/// Handles interrupts, after waiting for one if there is none. Returns with
/// interrupts disabled.
///
/// A simulated core returns `idle`, the context of the thread that runs the
/// simulation.
///
/// # Safety
///
/// Interrupts must be disabled only by the caller, which must expect that they
/// are handled in this call.
pub unsafe fn idle(_idle: *const ThreadContext) -> Option<*const ThreadContext> {
    // SAFETY: `wfi` also ends for a masked interrupt. The caller expects that it
    // is handled between the other two instructions.
    unsafe {
        asm!(
            "wfi",
            "msr daifclr, #2",
            "msr daifset, #2",
            options(nostack, preserves_flags),
        );
    }
    None
}

macro_rules! barriers {
    ($($(#[$meta:meta])* $name:ident = $($instruction:literal),+;)+) => {$(
        $(#[$meta])*
        #[inline]
        pub fn $name() {
            // SAFETY: A barrier only orders what the program does.
            unsafe { asm!($($instruction),+, options(nostack, preserves_flags)) };
        }
    )+};
}

barriers! {
    /// Waits until all cores and devices can see earlier accesses.
    #[doc(alias = "DataSynchronizationBarrier")]
    synchronize_data = "dsb sy";
    /// Waits until all cores can see earlier accesses.
    #[doc(alias = "DataSynchronizationBarrierInnerShareable")]
    synchronize_data_shareable = "dsb ish";
    /// Waits until all cores can see earlier writes.
    #[doc(alias = "DataSynchronizationBarrierInnerShareableStore")]
    synchronize_writes_shareable = "dsb ishst";
    /// Orders accesses for all cores and devices.
    #[doc(alias = "DataMemoryBarrier")]
    order_data = "dmb sy";
    /// Makes changes of system registers and of instructions visible to the
    /// instructions that follow.
    #[doc(alias = "InstructionMemoryBarrier")]
    synchronize_instructions = "isb";
    #[doc(alias = "EnsureInstructionConsistency")]
    synchronize_data_and_instructions = "dsb ish", "isb";
    #[doc(alias = "EnsureInstructionConsistencyFullSystem")]
    synchronize_data_and_instructions_system = "dsb sy", "isb";

    /// Forgets all instructions in the cache of this core.
    #[doc(alias = "InvalidateEntireInstructionCacheLocalImpl")]
    invalidate_local_instruction_cache = "ic iallu", "dsb ish", "isb";
    /// Forgets all instructions in the caches of all cores. The other cores still
    /// need [`synchronize_instructions`].
    #[doc(alias = "InvalidateEntireInstructionCacheGlobalImpl")]
    invalidate_instruction_caches = "ic ialluis", "dsb ish", "isb";

    /// Forgets all translations, on all cores.
    #[doc(alias = "InvalidateEntireTlb")]
    invalidate_tlb = "tlbi vmalle1is", "dsb ish", "isb";
    /// Forgets all translations of data, on all cores.
    #[doc(alias = "InvalidateEntireTlbDataOnly")]
    invalidate_tlb_for_data = "tlbi vmalle1is", "dsb ish";
}

/// Forgets the translations of one address space, on all cores.
#[doc(alias = "InvalidateTlbByAsid")]
pub fn invalidate_tlb_of_address_space(asid: u16) {
    // SAFETY: The processor reads the translations from memory again.
    unsafe {
        asm!(
            "tlbi aside1is, {}", "dsb ish", "isb",
            in(reg) u64::from(asid) << 48,
            options(nostack, preserves_flags),
        );
    }
}

/// Returns the values for the last exception. They change with the next one.
pub fn exception_registers() -> ExceptionRegisters {
    ExceptionRegisters {
        esr: read_register!(esr_el1),
        far: read_register!(far_el1),
        afsr0: read_register!(afsr0_el1),
        afsr1: read_register!(afsr1_el1),
    }
}

/// Returns `par_el1` for an address, or `None` if this access to it would fail.
macro_rules! translate {
    ($access:literal, $address:expr) => {{
        const HAS_FAILED: u64 = 1;
        let result: u64;
        let _interrupts = disable_interrupts();
        // SAFETY: This only translates the address.
        unsafe {
            asm!(
                concat!("at ", $access, ", {}"), "isb", "mrs {}, par_el1",
                in(reg) $address,
                out(reg) result,
                options(nostack, preserves_flags),
            );
        }
        (result & HAS_FAILED == 0).then_some(result)
    }};
}

/// Returns where an address of the kernel is in the memory, or `None` if nothing
/// is mapped there.
#[doc(alias = "GetPhysicalAddressReadable")]
pub fn physical_address(address: VirtualAddress) -> Option<PhysicalAddress> {
    const PAGE: u64 = 0xFFFF_FFFF_F000;
    let page = translate!("s1e1r", address.get())? & PAGE;
    Some(PhysicalAddress::new(page) + address.offset_in(PAGE_SIZE))
}

/// Returns true if the process can write to an address and the memory there is
/// normal and cached. An atomic access to other memory can fail or never succeed.
#[doc(alias = "CanAccessAtomic")]
pub fn can_process_update(address: ProcessAddress) -> bool {
    const NORMAL_AND_CACHED: u64 = 0xFF;
    translate!("s1e0w", address.get()).is_some_and(|result| result >> 56 == NORMAL_AND_CACHED)
}

/// Returns the registers `cpuactlr_el1` and `cpuectlr_el1`, or zeros if this is
/// neither a Cortex-A53 nor a Cortex-A57.
pub fn implementation_controls() -> (u64, u64) {
    const ARM: u64 = 0x41;
    const CORTEX_A53: u64 = 0xD03;
    const CORTEX_A57: u64 = 0xD07;
    let id = read_register!(midr_el1);
    let (implementer, part) = (id >> 24 & 0xFF, id >> 4 & 0xFFF);
    if implementer != ARM || !matches!(part, CORTEX_A53 | CORTEX_A57) {
        return (0, 0);
    }
    (read_register!(s3_1_c15_c2_0), read_register!(s3_1_c15_c2_1))
}

/// Reads a word of the kernel after an error. Returns `None` if there is no normal
/// memory at the address that the kernel can write.
#[doc(alias = "GetPhysicalAddressWritable")]
pub fn read_kernel_memory(address: VirtualAddress) -> Option<u64> {
    const IS_KERNEL: u64 = 1 << 63;
    if address.get() & IS_KERNEL == 0 || !address.is_aligned(size_of::<u64>()) {
        return None;
    }
    let is_device = translate!("s1e1w", address.get())? >> 60 == 0;
    if is_device {
        return None;
    }
    let value;
    // SAFETY: The address has normal memory. Rust does not see the access, so it
    // does not matter what else uses the memory.
    unsafe {
        asm!(
            "ldr {}, [{}]",
            out(reg) value,
            in(reg) address.get(),
            options(nostack, readonly, preserves_flags),
        );
    }
    Some(value)
}

/// Forgets the translation of one page of data, on all cores.
#[doc(alias = "InvalidateTlbByVaDataOnly")]
pub fn invalidate_tlb_of_page(address: ProcessAddress) {
    let page = address.get() >> 12 & 0xFFF_FFFF_FFFF;
    // SAFETY: As above.
    unsafe {
        asm!(
            "tlbi vaae1is, {}", "dsb ish",
            in(reg) page,
            options(nostack, preserves_flags),
        );
    }
}

/// Makes the current core use the address space of another process.
///
/// # Safety
///
/// `ttbr` must describe a table that stays valid as long as it is used, and that
/// maps nothing which breaks the memory safety of the kernel.
#[doc(alias = "SwitchProcess")]
pub unsafe fn switch_address_space(ttbr: u64, process_id: u32) {
    // SAFETY: The kernel does not access memory through this table, except where
    // it expects anything.
    unsafe { write_register!(ttbr0_el1, ttbr) };
    // SAFETY: Only debuggers use this value.
    unsafe { write_register!(contextidr_el1, u64::from(process_id)) };
    synchronize_instructions();
}

/// Sets the address of the thread local region that the process can read.
#[doc(alias = "SwitchThreadLocalRegion")]
pub fn set_thread_local_region(address: ProcessAddress) {
    // SAFETY: The kernel does not use this register.
    unsafe { write_register!(tpidrro_el0, address.get()) };
}
