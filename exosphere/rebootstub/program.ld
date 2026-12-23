/* SPDX-License-Identifier: GPL-2.0-only */
/* Copyright (c) Atmosphère-NX */

ENTRY(_start)

MEMORY
{
    main : ORIGIN = 0x4003F000, LENGTH = 4K
}

SECTIONS
{
    .text :
    {
        KEEP(*(.text.start))
        *(.text .text.*)
        *(.rodata .rodata.*)
        . = ALIGN(16);
    } >main

    /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.attributes .comment .note .note.*) }

    /* Nothing would clear or copy them. */
    .data : { *(.data .data.* .got .got.* .bss .bss.* COMMON) } >main
    ASSERT(SIZEOF(.data) == 0, "this program cannot have variables")
}
