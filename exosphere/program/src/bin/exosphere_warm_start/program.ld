/* SPDX-License-Identifier: GPL-2.0-only */
/* Copyright (c) Atmosphère-NX */

ENTRY(_start)

MEMORY
{
    main : ORIGIN = 0x7C012800, LENGTH = 2K
}

SECTIONS
{
    .text :
    {
        KEEP(*(.text.start))
        *(.text .text.*)
        *(.rodata .rodata.*)
    } >main

    /DISCARD/ : { *(.eh_frame .eh_frame_hdr .comment .note .note.*) }

    /* The image has no memory for variables. */
    .data : { *(.data .data.* .got .got.* .bss .bss.* COMMON) } >main
    ASSERT(SIZEOF(.data) == 0, "this program cannot have variables")
}
