// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The code that a core runs before it uses virtual addresses.
//!
//! All of it is in one page, together with the constants that it needs. This page
//! stays mapped where it is in memory, so that turning on the memory management
//! unit does not change the address of the next instruction.

use core::arch::{asm, global_asm};
use core::mem::offset_of;
use core::ops::Range;

use ams_common::TargetFirmware;
use ams_kern_arch::cpu;
use ams_kern_arch::start::StartArguments;
use ams_kern_base::cache;
use ams_kern_base::secure_monitor::{self, Failure};
use ams_kern_boot::image::SystemRegisters;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, VirtualAddress};
use ams_kern_core::cpu::CoreId;

use crate::setup::{State, enter, prepare};

// The tools that build the package read the start of the program and the metadata.
// The loader reads the layout.
global_asm!(
    ".section .text.start, \"ax\"",
    ".global _start",
    "_start:",
    "b start_first_core",
    ".ascii \"MSS1\"",
    ".word metadata - _start",
    //
    ".section .start_page, \"ax\"",
    ".balign 0x1000",
    ".global start_page",
    "start_page:",
    "start_first_core:",
    "bl enter_real_mode",
    // The version of the system from the secure monitor. The board of QEMU has none,
    // so there it is the one that the package is for.
    #[cfg(not(feature = "qemu-virt"))]
    "mov w0, #0x0004",
    #[cfg(not(feature = "qemu-virt"))]
    "movk w0, #0xC300, lsl #16",
    #[cfg(not(feature = "qemu-virt"))]
    "mov w1, #{version}",
    #[cfg(not(feature = "qemu-virt"))]
    "smc #1",
    #[cfg(not(feature = "qemu-virt"))]
    "cbnz x0, stop",
    #[cfg(not(feature = "qemu-virt"))]
    "adr x0, metadata_firmware",
    #[cfg(not(feature = "qemu-virt"))]
    "str w1, [x0]",
    // The loader maps the kernel and returns to where this page is then. It also
    // returns what it leaves behind, and the distance to the virtual address.
    "adrp x0, _start",
    "adr x1, metadata_layout",
    "adr x2, metadata_initial_processes",
    "ldr x3, [x2]",
    "add x2, x2, x3",
    "adr x4, metadata_loader",
    "ldr x3, [x4]",
    "add x3, x3, x4",
    "blr x3",
    "mov x24, x1",
    "adrp x16, {prepare}",
    "add x16, x16, :lo12:{prepare}",
    "add x16, x16, x24",
    "mov x29, xzr",
    "blr x16",
    "ldr x1, [x0, #{state_stack}]",
    "mov sp, x1",
    "adrp x16, {enter}",
    "add x16, x16, :lo12:{enter}",
    "add x16, x16, x24",
    "mov x29, xzr",
    "mov x30, xzr",
    "br x16",
    //
    // Gets the physical address of its `StartArguments`.
    ".global start_other_core",
    "start_other_core:",
    "mov x20, x0",
    "bl enter_real_mode",
    "adr x1, system_registers",
    "ldp x2, x3, [x1, #{ttbr0}]",
    "msr ttbr0_el1, x2",
    "msr ttbr1_el1, x3",
    "ldp x2, x3, [x1, #{tcr}]",
    "msr tcr_el1, x2",
    "msr mair_el1, x3",
    "ldr x3, [x1, #{sctlr}]",
    // Only Cortex-A53 and Cortex-A57 have these registers.
    "mrs x1, midr_el1",
    "ubfx x2, x1, #24, #8",
    "cmp x2, #0x41",
    "b.ne 2f",
    "ubfx x2, x1, #4, #12",
    "cmp x2, #0xD07",
    "b.eq 1f",
    "cmp x2, #0xD03",
    "b.ne 2f",
    "1:",
    "ldp x1, x2, [x20, #{auxiliary}]",
    "msr s3_1_c15_c2_0, x1",
    "msr s3_1_c15_c2_1, x2",
    "2:",
    "dsb sy",
    "isb",
    "ldp x2, x1, [x20, #{stack}]",
    "ldr x0, [x20, #{argument}]",
    "msr sctlr_el1, x3",
    "dsb sy",
    "isb",
    "mov sp, x2",
    "msr tpidr_el1, xzr",
    "mov x29, xzr",
    "mov x30, xzr",
    "br x1",
    //
    "stop:",
    "b stop",
    //
    // Empties all caches and turns them off, together with the memory management
    // unit. There is no stack, so this keeps the return address in a register.
    "enter_real_mode:",
    "msr daifset, #0xF",
    "mrs x1, currentel",
    "cmp x1, #0x4",
    "b.ne stop",
    "mov x15, x30",
    // The caches of this core, the shared ones, and then its own ones again.
    "mrs x10, clidr_el1",
    "ubfx x9, x10, #21, #3",
    "ubfx x10, x10, #24, #3",
    "mov x11, xzr",
    "mov x12, x9",
    "bl flush_levels",
    "mov x11, x9",
    "mov x12, x10",
    "bl flush_levels",
    "mov x11, xzr",
    "mov x12, x9",
    "bl flush_levels",
    "tlbi vmalle1is",
    "dsb sy",
    "isb",
    "ic ialluis",
    "dsb sy",
    "isb",
    "mrs x1, sctlr_el1",
    "mov x2, #0x1005",
    "bic x1, x1, x2",
    "msr sctlr_el1, x1",
    "dsb sy",
    "isb",
    "ret x15",
    //
    // Writes back and forgets the levels from x11 up to x12.
    "flush_levels:",
    "1:",
    "cmp x11, x12",
    "b.hs 4f",
    "lsl x1, x11, #1",
    "msr csselr_el1, x1",
    "isb",
    "mrs x2, ccsidr_el1",
    "dsb sy",
    "and x3, x2, #0x7",
    "add x3, x3, #4",
    "ubfx x4, x2, #3, #10",
    "clz w5, w4",
    // For each way and each set.
    "2:",
    "ubfx x6, x2, #13, #15",
    "3:",
    "lsl x7, x4, x5",
    "lsl x8, x6, x3",
    "orr x7, x7, x8",
    "orr x7, x7, x1",
    "dc cisw, x7",
    "subs x6, x6, #1",
    "b.hs 3b",
    "subs x4, x4, #1",
    "b.hs 2b",
    "add x11, x11, #1",
    "b 1b",
    "4:",
    "dsb sy",
    "ret",
    //
    ".balign 8",
    ".global metadata",
    "metadata:",
    // How far behind these words the archive and the loader are. The tool that
    // builds the package sets them.
    "metadata_initial_processes:",
    ".quad 0",
    "metadata_loader:",
    ".quad 0",
    ".global metadata_firmware",
    "metadata_firmware:",
    ".word 0xCCCCCCCC",
    "metadata_layout:",
    ".irp symbol, _start, __rodata_start, __rodata_start, __data_start, __data_start, \
        __bss_start, __bss_start, __bss_end, __bss_end, _DYNAMIC, __init_array_start, \
        __init_array_end, system_registers",
    ".word \\symbol - metadata_layout",
    ".endr",
    ".global metadata_end",
    "metadata_end:",
    ".balign 8",
    // The loader sets these.
    ".global system_registers",
    "system_registers:",
    ".fill {registers_size}, 1, 0",
    #[cfg(not(feature = "qemu-virt"))]
    version = const secure_monitor::ConfigItem::ExosphereApiVersion as u32,
    prepare = sym prepare,
    enter = sym enter,
    state_stack = const offset_of!(State, stack),
    ttbr0 = const offset_of!(SystemRegisters, ttbr0),
    tcr = const offset_of!(SystemRegisters, tcr),
    sctlr = const offset_of!(SystemRegisters, sctlr),
    auxiliary = const offset_of!(StartArguments, auxiliary_control),
    stack = const offset_of!(StartArguments, stack),
    argument = const offset_of!(StartArguments, argument),
    registers_size = const size_of::<SystemRegisters>(),
);

const _: () = {
    assert!(offset_of!(SystemRegisters, ttbr1) == offset_of!(SystemRegisters, ttbr0) + 8);
    assert!(offset_of!(SystemRegisters, mair) == offset_of!(SystemRegisters, tcr) + 8);
    assert!(offset_of!(StartArguments, entry) == offset_of!(StartArguments, stack) + 8);
    let auxiliary = offset_of!(StartArguments, auxiliary_control);
    assert!(offset_of!(StartArguments, extended_control) == auxiliary + 8);
};

unsafe extern "C" {
    static _start: u8;
    static __bss_end: u8;
    static start_page: u8;
    static metadata_firmware: u32;
    static system_registers: SystemRegisters;
    fn start_other_core();
}

fn address_of<T>(symbol: *const T) -> VirtualAddress {
    VirtualAddress::new(symbol.expose_provenance() as u64)
}

/// Returns where the kernel is mapped, up to the end of its bss.
pub fn code() -> Range<VirtualAddress> {
    address_of(&raw const _start)..address_of(&raw const __bss_end)
}

/// Returns the version of the system, which the monitor has told the first core.
pub fn target_firmware() -> TargetFirmware {
    // SAFETY: Nothing writes to it since the kernel is mapped.
    TargetFirmware::from_raw(unsafe { metadata_firmware })
}

/// Returns the registers that all cores start with.
pub fn registers() -> &'static SystemRegisters {
    // SAFETY: As above.
    unsafe { &system_registers }
}

/// Returns the address of the code for a core whose memory management unit is off.
/// It gets the physical address of [`StartArguments`].
#[doc(alias = "StartOtherCore")]
pub fn start_code() -> VirtualAddress {
    address_of(start_other_core as *const ())
}

/// Starts to use the registers of the kernel. The loader has set all of them, but
/// it can still execute memory that it writes.
pub fn protect_code() {
    // SAFETY: Only the start page is mapped at another address too, and the kernel
    // never writes to its code.
    unsafe {
        asm!(
            "msr sctlr_el1, {}",
            "dsb sy",
            "isb",
            in(reg) registers().sctlr,
            options(nostack, preserves_flags),
        );
    }
    // Entries of the TLB can still have the permissions from before.
    cpu::invalidate_tlb();
}

/// Starts another core with its arguments.
///
/// # Safety
///
/// The arguments must be valid for a core that is not running yet.
#[doc(alias = "TurnOnCpu")]
pub unsafe fn start_core(core: CoreId, arguments: &'static StartArguments) -> Result<(), Failure> {
    let physical = |address: VirtualAddress| -> PhysicalAddress {
        cpu::physical_address(address).expect("the kernel is mapped")
    };
    let arguments = address_of(arguments);
    // The core reads both without its caches.
    cache::store(arguments, size_of::<StartArguments>());
    cache::store(address_of(&raw const start_page), PAGE_SIZE);
    // SAFETY: The caller promises that the arguments are valid.
    unsafe { secure_monitor::start_core(core, physical(start_code()), physical(arguments).get()) }
}
