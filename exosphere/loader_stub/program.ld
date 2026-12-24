/* SPDX-License-Identifier: GPL-2.0-only */
/* Copyright (c) Atmosphère-NX */

ENTRY(_start)

MEMORY
{
    /* The boot loader puts the file there, with a marker of four bytes at its
       end. */
    main : ORIGIN = 0x40030000, LENGTH = 0xE000 - 4
}

SECTIONS
{
    .text :
    {
        KEEP(*(.text.start))
        *(.text .text.*)
        *(.rodata .rodata.*)
        . = ALIGN(8);
    } >main

    .boot_code :
    {
        __boot_code_start = .;
        KEEP(*(.boot_code))
        __boot_code_end = .;
    } >main

    .program :
    {
        __program_start = .;
        KEEP(*(.program))
        __program_end = .;
    } >main

    /* The boot code goes there. This overwrites the program, but that is in its
       place by then. */
    ASSERT(__boot_code_end <= 0x40032000, "the boot code overwrites itself")

    /DISCARD/ : { *(.eh_frame .eh_frame_hdr .comment .note .note.*) }

    /* Nothing would clear them. */
    .data : { *(.data .data.* .got .got.* .bss .bss.* COMMON) } >main
    ASSERT(SIZEOF(.data) == 0, "this program cannot have variables")
}
