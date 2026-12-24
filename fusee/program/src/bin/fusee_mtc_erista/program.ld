/* SPDX-License-Identifier: GPL-2.0-only */
/* Copyright (c) Atmosphère-NX */

ENTRY(_start)

MEMORY
{
    /* `ams-pack` puts a hash into the last word. */
    program : ORIGIN = 0x4002C000, LENGTH = 80K - 4
}

SECTIONS
{
    .text :
    {
        KEEP(*(.text.start))
        *(.text .text.*)
    } >program

    .rodata : { *(.rodata .rodata.*) } >program
    .data : { *(.data .data.* .got .got.*) } >program

    /* A part of the image, so nothing has to clear it. */
    .bss (NOLOAD) : { *(.bss .bss.* COMMON) } >program

    /DISCARD/ : { *(.eh_frame .eh_frame_hdr .ARM.exidx .ARM.exidx.* .comment .note .note.*) }
}
