// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

//! The first instructions of the process.

use core::arch::global_asm;

use crate::hooks;

// Everything of this program is in the executable section of the process, so
// the first thing is to make the data accessible. Then the addresses in it are
// corrected. The process behind it starts with the registers and the stack that
// the kernel prepared.
global_asm!(
    ".section .text.jmp, \"ax\", %progbits",
    ".global _start",
    "_start:",
    "b 10f",
    ".org _start + 0xC",
    "b {read}",
    ".org _start + 0x18",
    "b {write}",
    ".section .text.start, \"ax\", %progbits",
    "10:",
    "sub sp, sp, #0x20",
    "stp x0, x1, [sp]",
    "str x30, [sp, #0x10]",
    // SetProcessMemoryPermission for the constants, to read only.
    "mov w0, #{current_process}",
    "adrp x1, __rodata_start",
    "adrp x2, __data_start",
    "sub x2, x2, x1",
    "mov x3, #1",
    "svc #0x73",
    "cbnz w0, 90f",
    // The same for the variables, to read and write.
    "mov w0, #{current_process}",
    "adrp x1, __data_start",
    "adrp x2, __bss_end",
    "add x2, x2, :lo12:__bss_end",
    "add x2, x2, #0xFFF",
    "and x2, x2, #~0xFFF",
    "sub x2, x2, x1",
    "mov x3, #3",
    "svc #0x73",
    "cbnz w0, 90f",
    "adrp x0, __bss_start",
    "add x0, x0, :lo12:__bss_start",
    "adrp x1, __bss_end",
    "add x1, x1, :lo12:__bss_end",
    "20:",
    "cmp x0, x1",
    "b.hs 30f",
    "str xzr, [x0], #8",
    "b 20b",
    // Find DT_RELA and DT_RELASZ.
    "30:",
    "adrp x9, __text_start",
    "add x9, x9, :lo12:__text_start",
    "adrp x10, __dynamic_start",
    "add x10, x10, :lo12:__dynamic_start",
    "mov x11, xzr",
    "mov x12, xzr",
    "40:",
    "ldp x13, x14, [x10], #16",
    "cbz x13, 50f",
    "cmp x13, #7",
    "csel x11, x14, x11, eq",
    "cmp x13, #8",
    "csel x12, x14, x12, eq",
    "b 40b",
    // Apply every R_AARCH64_RELATIVE.
    "50:",
    "add x11, x9, x11",
    "add x12, x11, x12",
    "60:",
    "cmp x11, x12",
    "b.hs 70f",
    "ldp x13, x14, [x11], #16",
    "ldr x15, [x11], #8",
    "cmp w14, #0x403",
    "b.ne 60b",
    "add x15, x9, x15",
    "str x15, [x9, x13]",
    "b 60b",
    "70:",
    "adrp x0, __bss_end",
    "add x0, x0, :lo12:__bss_end",
    "add x0, x0, #0xFFF",
    "and x19, x0, #~0xFFF",
    "mov x0, x19",
    "bl {start}",
    "mov x16, x19",
    "ldr x30, [sp, #0x10]",
    "ldp x0, x1, [sp]",
    "add sp, sp, #0x20",
    "br x16",
    "90:",
    "b 90b",
    read = sym hooks::read,
    write = sym hooks::write,
    start = sym start,
    current_process = const 0xFFFF_8001_u32,
);

/// Gets the address of the code of the file system process, which starts on the
/// page after this program.
extern "C" fn start(process: usize) {
    // SAFETY: The boot loader puts the process there, and it starts after this
    // function returns.
    unsafe { hooks::install(process) };
}
