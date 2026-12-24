/* SPDX-License-Identifier: GPL-2.0-only */
/* Copyright (c) Atmosphère-NX */

ENTRY(_start)

MEMORY
{
    /* The last page is for the report about the error. */
    main : ORIGIN = 0x1F00D0000, LENGTH = 0x20000 - 0x1000
}

SECTIONS
{
    .text :
    {
        KEEP(*(.text.start))
        *(.text .text.*)
    } >main

    .rodata : { *(.rodata .rodata.*) } >main

    .data :
    {
        *(.data .data.* .got .got.*)
        . = ALIGN(16);
    } >main

    /* The boot loader has this much space for the file. */
    ASSERT(. <= ORIGIN(main) + 0x1C000, "the program is too large")

    .bss (NOLOAD) :
    {
        __bss_start = .;
        *(.bss .bss.* COMMON)
        . = ALIGN(16);
        __bss_end = .;
    } >main

    /DISCARD/ : { *(.eh_frame .eh_frame_hdr .comment .note .note.*) }
}
