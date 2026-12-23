// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Instructions that access the memory of the current process and can fail.
//!
//! All of them are in one block, so an exception handler can tell from the
//! address of an instruction that it belongs here. Then it continues at the
//! address in `x30` with zero in `x0` and all other registers unchanged. So
//! these functions use no stack, and zero always means a fault.
//!
//! The copies use the access rights of the process, even though the kernel runs
//! them. An address of the kernel is a fault for them.

use core::arch::global_asm;
use core::ops::Range;

global_asm!(
    r#"
    .pushsection .text.ams_kern_user_access, "ax", %progbits
    .balign 16

    .macro ams_kern_function name
    .globl \name
    .hidden \name
    .type \name, %function
    \name:
    .endm

    ams_kern_function ams_kern_user_access_start

    ams_kern_function ams_kern_read_user_bytes
    cbz x2, 2f
    add x3, x1, x2
1:  ldtrb w2, [x1]
    strb w2, [x0], #1
    add x1, x1, #1
    cmp x1, x3
    b.ne 1b
2:  mov x0, #1
    ret

    ams_kern_function ams_kern_write_user_bytes
    cbz x2, 2f
    add x3, x1, x2
1:  ldrb w2, [x1], #1
    sttrb w2, [x0]
    add x0, x0, #1
    cmp x1, x3
    b.ne 1b
2:  mov x0, #1
    ret

    .macro ams_kern_read_user name, register, size
    ams_kern_function \name
1:  cmp x2, #0x3F
    b.ls 2f
    ldtr x4, [x1, #0x00]
    ldtr x5, [x1, #0x08]
    ldtr x6, [x1, #0x10]
    ldtr x7, [x1, #0x18]
    ldtr x8, [x1, #0x20]
    ldtr x9, [x1, #0x28]
    ldtr x10, [x1, #0x30]
    ldtr x11, [x1, #0x38]
    stp x4, x5, [x0, #0x00]
    stp x6, x7, [x0, #0x10]
    stp x8, x9, [x0, #0x20]
    stp x10, x11, [x0, #0x30]
    add x0, x0, #0x40
    add x1, x1, #0x40
    sub x2, x2, #0x40
    b 1b
2:  cbz x2, 3f
    ldtr \register, [x1]
    str \register, [x0], #\size
    add x1, x1, #\size
    sub x2, x2, #\size
    b 2b
3:  mov x0, #1
    ret
    .endm

    ams_kern_read_user ams_kern_read_user_words, w4, 4
    ams_kern_read_user ams_kern_read_user_doublewords, x4, 8

    .macro ams_kern_write_user name, register, size
    ams_kern_function \name
1:  cmp x2, #0x3F
    b.ls 2f
    ldp x4, x5, [x1, #0x00]
    ldp x6, x7, [x1, #0x10]
    ldp x8, x9, [x1, #0x20]
    ldp x10, x11, [x1, #0x30]
    sttr x4, [x0, #0x00]
    sttr x5, [x0, #0x08]
    sttr x6, [x0, #0x10]
    sttr x7, [x0, #0x18]
    sttr x8, [x0, #0x20]
    sttr x9, [x0, #0x28]
    sttr x10, [x0, #0x30]
    sttr x11, [x0, #0x38]
    add x0, x0, #0x40
    add x1, x1, #0x40
    sub x2, x2, #0x40
    b 1b
2:  cbz x2, 3f
    ldr \register, [x1], #\size
    sttr \register, [x0]
    add x0, x0, #\size
    sub x2, x2, #\size
    b 2b
3:  mov x0, #1
    ret
    .endm

    ams_kern_write_user ams_kern_write_user_words, w4, 4
    ams_kern_write_user ams_kern_write_user_doublewords, x4, 8

    ams_kern_function ams_kern_read_user_string
    cbz x2, 3f
    mov x4, x1
    add x3, x1, x2
1:  ldtrb w2, [x1]
    strb w2, [x0], #1
    add x1, x1, #1
    cbz w2, 2f
    cmp x1, x3
    b.ne 1b
2:  sub x0, x1, x4
    ret
3:  mov x0, #0
    ret

    ams_kern_function ams_kern_read_privileged_word
    ldr w2, [x1]
    str w2, [x0]
    mov x0, #1
    ret

    ams_kern_function ams_kern_update_lock
1:  ldaxr w4, [x1]
    orr w5, w4, w3
    cmp w4, wzr
    csel w5, w2, w5, eq
    stlxr w6, w5, [x1]
    cbnz w6, 1b
    str w4, [x0]
    mov x0, #1
    ret

    ams_kern_function ams_kern_update_if_equal
1:  ldaxr w4, [x1]
    cmp w4, w2
    b.eq 2f
    clrex
    b 3f
2:  stlxr w5, w3, [x1]
    cbnz w5, 1b
3:  str w4, [x0]
    mov x0, #1
    ret

    ams_kern_function ams_kern_decrement_if_less
1:  ldaxr w3, [x1]
    cmp w3, w2
    b.lt 2f
    clrex
    b 3f
2:  sub w4, w3, #1
    stlxr w5, w4, [x1]
    cbnz w5, 1b
3:  str w3, [x0]
    mov x0, #1
    ret

    .macro ams_kern_maintain_cache name, operation
    ams_kern_function \name
    cmp x1, x0
    b.eq 2f
1:  dc \operation, x0
    add x0, x0, #0x40
    cmp x1, x0
    b.ne 1b
2:  mov x0, #1
    ret
    .endm

    ams_kern_maintain_cache ams_kern_store_cache, cvac
    ams_kern_maintain_cache ams_kern_flush_cache, civac
    ams_kern_maintain_cache ams_kern_invalidate_cache, ivac

    // Reading a device can fail without a wrong address. The caller gets a value
    // with all bits set then, so a fault first continues at label 4.
    .macro ams_kern_read_io name, load, store, size
    ams_kern_function \name
    cbz x2, 3f
    mov x4, x0
    mov x5, x1
    add x7, x1, x2
    mov x8, x30
    adr x10, 4f
1:  mov x30, x10
    \load w9, [x5]
    dsb sy
    nop
2:  mov x30, x8
    \store w9, [x4]
    add x4, x4, #\size
    add x5, x5, #\size
    cmp x5, x7
    b.ne 1b
3:  mov x0, #1
    ret
4:  mov w9, #0xFFFFFFFF
    b 2b
    .endm

    ams_kern_read_io ams_kern_read_io_word, ldtr, sttr, 4
    ams_kern_read_io ams_kern_read_io_halfword, ldtrh, sttrh, 2
    ams_kern_read_io ams_kern_read_io_byte, ldtrb, sttrb, 1

    .macro ams_kern_write_io name, load, store, size
    ams_kern_function \name
    cbz x2, 3f
    mov x4, x0
    mov x5, x1
    add x7, x1, x2
    mov x8, x30
    adr x10, 2f
1:  \load w9, [x5]
    mov x30, x10
    \store w9, [x4]
    dsb sy
2:  mov x30, x8
    add x4, x4, #\size
    add x5, x5, #\size
    cmp x5, x7
    b.ne 1b
3:  mov x0, #1
    ret
    .endm

    ams_kern_write_io ams_kern_write_io_word, ldtr, sttr, 4
    ams_kern_write_io ams_kern_write_io_halfword, ldtrh, sttrh, 2
    ams_kern_write_io ams_kern_write_io_byte, ldtrb, sttrb, 1

    ams_kern_function ams_kern_user_access_end

    .purgem ams_kern_function
    .purgem ams_kern_read_user
    .purgem ams_kern_write_user
    .purgem ams_kern_maintain_cache
    .purgem ams_kern_read_io
    .purgem ams_kern_write_io
    .popsection
    "#
);

unsafe extern "C" {
    fn ams_kern_user_access_start();
    fn ams_kern_user_access_end();

    pub fn ams_kern_read_user_bytes(to: *mut u8, from: u64, size: usize) -> usize;
    pub fn ams_kern_read_user_words(to: *mut u8, from: u64, size: usize) -> usize;
    pub fn ams_kern_read_user_doublewords(to: *mut u8, from: u64, size: usize) -> usize;
    pub fn ams_kern_write_user_bytes(to: u64, from: *const u8, size: usize) -> usize;
    pub fn ams_kern_write_user_words(to: u64, from: *const u8, size: usize) -> usize;
    pub fn ams_kern_write_user_doublewords(to: u64, from: *const u8, size: usize) -> usize;
    /// Returns how many bytes there are with the zero at the end, if it has one.
    pub fn ams_kern_read_user_string(to: *mut u8, from: u64, size: usize) -> usize;
    /// Reads with the access rights of the kernel.
    pub fn ams_kern_read_privileged_word(to: *mut u32, from: u64) -> usize;
    pub fn ams_kern_update_lock(old: *mut u32, address: u64, if_zero: u32, mask: u32) -> usize;
    pub fn ams_kern_update_if_equal(old: *mut i32, address: u64, expected: i32, new: i32) -> usize;
    pub fn ams_kern_decrement_if_less(old: *mut i32, address: u64, limit: i32) -> usize;
    pub fn ams_kern_store_cache(start: u64, end: u64) -> usize;
    pub fn ams_kern_flush_cache(start: u64, end: u64) -> usize;
    pub fn ams_kern_invalidate_cache(start: u64, end: u64) -> usize;
    pub fn ams_kern_read_io_word(to: u64, from: u64, size: usize) -> usize;
    pub fn ams_kern_read_io_halfword(to: u64, from: u64, size: usize) -> usize;
    pub fn ams_kern_read_io_byte(to: u64, from: u64, size: usize) -> usize;
    pub fn ams_kern_write_io_word(to: u64, from: u64, size: usize) -> usize;
    pub fn ams_kern_write_io_halfword(to: u64, from: u64, size: usize) -> usize;
    pub fn ams_kern_write_io_byte(to: u64, from: u64, size: usize) -> usize;
}

/// Returns the addresses of the instructions whose faults the exception handler
/// has to turn into a result.
#[doc(alias = "UserspaceAccessFunctionAreaBegin")]
#[doc(alias = "UserspaceAccessFunctionAreaEnd")]
pub fn fault_range() -> Range<usize> {
    ams_kern_user_access_start as *const () as usize..ams_kern_user_access_end as *const () as usize
}
