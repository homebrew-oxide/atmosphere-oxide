// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The program that the kernel calls first of all.
//!
//! It puts the kernel in its place and maps it at a random address. Then it returns
//! to the kernel, with a stack and the page tables for the rest of its start.

#![no_std]
#![no_main]

use core::arch::global_asm;
use core::mem::{MaybeUninit, offset_of};
use core::panic::PanicInfo;

use ams_kern_boot::image::Handover;
use ams_kern_boot::loader::{Input, load};
use ams_kern_boot::physical::PhysicalMemory;
use ams_kern_boot::{board, relocation};
use ams_kern_core::address::PhysicalAddress;
use ams_kern_memory::layout::resource_region_size;

/// What the kernel gets back.
#[repr(C, align(16))]
struct Return {
    handover: Handover,
    /// The end of the stack.
    stack: u64,
    /// Where the kernel continues, which is not where it was.
    address: u64,
    /// What to add to that to get the virtual address.
    distance: u64,
}

// The kernel calls this with the addresses of itself, its layout, the archive with
// the first processes and this program. The memory management unit is off.
global_asm!(
    ".section .text.start, \"ax\"",
    ".global _start",
    "_start:",
    "b 1f",
    ".ascii \"MLD0\"",
    // The version of the system and a value that nobody knows. Nothing reads them.
    ".word 0xCCCCCCCC",
    ".word 0xCCCCCCCC",
    "1:",
    "adrp x16, __bss_start",
    "add x16, x16, :lo12:__bss_start",
    "adrp x17, __bss_end",
    "add x17, x17, :lo12:__bss_end",
    "2:",
    "cmp x16, x17",
    "b.hs 3f",
    "str xzr, [x16], #8",
    "b 2b",
    "3:",
    "adrp x16, __stack_end",
    "add x16, x16, :lo12:__stack_end",
    "sub sp, x16, #{return_size}",
    // An exception just stops, and there is no thread yet.
    "msr tpidr_el1, xzr",
    "msr cntv_cval_el0, xzr",
    "adrp x16, vectors",
    "add x16, x16, :lo12:vectors",
    "msr vbar_el1, x16",
    "isb",
    "mov x3, x30",
    "mov x4, sp",
    "mov x29, xzr",
    "bl {main}",
    "mov x0, sp",
    "ldp x2, x3, [sp, #{stack}]",
    "ldr x1, [sp, #{distance}]",
    "mov sp, x2",
    "br x3",
    ".balign 0x800",
    "vectors:",
    ".rept 16",
    ".balign 0x80",
    "b .",
    ".endr",
    return_size = const size_of::<Return>(),
    stack = const offset_of!(Return, stack),
    distance = const offset_of!(Return, distance),
    main = sym main,
);

const _: () = assert!(
    offset_of!(Return, handover) == 0
        && offset_of!(Return, address) == offset_of!(Return, stack) + size_of::<u64>()
);

unsafe extern "C" {
    static _start: u8;
    static __bss_end: u8;
    static _DYNAMIC: u8;
}

extern "C" fn main(
    kernel: u64,
    layout: u64,
    initial_processes: u64,
    return_address: u64,
    result: &mut MaybeUninit<Return>,
) {
    // SAFETY: Virtual and physical addresses are the same now. The loader maps
    // itself and all memory that it uses afterwards at the same addresses.
    let mut memory = unsafe { PhysicalMemory::new(0) };
    let start = (&raw const _start).addr() as u64;
    let dynamic = (&raw const _DYNAMIC).addr() as u64;
    relocation::relocate(&mut memory, start, dynamic, |_, address| {
        PhysicalAddress::new(address)
    });

    let end = (&raw const __bss_end).addr() as u64;
    let input = Input {
        kernel: PhysicalAddress::new(kernel),
        layout: PhysicalAddress::new(layout),
        initial_processes: PhysicalAddress::new(initial_processes),
        loader: PhysicalAddress::new(start)..PhysicalAddress::new(end),
        memory: board::main_memory(),
        resource_size: resource_region_size(board::has_more_threads()),
    };
    let loaded = load(&mut memory, &input);
    let return_address = PhysicalAddress::new(return_address);
    let (address, physical) = loaded.addresses_of(&memory, return_address);
    result.write(Return {
        handover: loaded.handover,
        stack: loaded.stack.get(),
        address: physical.get(),
        distance: address.get() - physical.get(),
    });
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
