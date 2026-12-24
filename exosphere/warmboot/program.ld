/* SPDX-License-Identifier: GPL-2.0-only */
/* Copyright (c) Atmosphère-NX */

ENTRY(_start)

MEMORY
{
    /* The boot ROM copies the firmware there. The size is what the monitor has
       in DRAM for it. */
    main : ORIGIN = 0x40010000, LENGTH = 0x17C0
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

    __total_size__ = SIZEOF(.text);
    __executable_size__ = SIZEOF(.text) - (_start - ORIGIN(main));

    /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.attributes .comment .note .note.*) }

    /* Nothing would clear or copy them. */
    .data : { *(.data .data.* .got .got.* .bss .bss.* COMMON) } >main
    ASSERT(SIZEOF(.data) == 0, "this program cannot have variables")
}
