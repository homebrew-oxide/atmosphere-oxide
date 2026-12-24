/* SPDX-License-Identifier: GPL-2.0-only */
/* Copyright (c) Atmosphère-NX */

ENTRY(_start)

MEMORY
{
    /* The stack comes down from 0x40009000. By the time it gets here, this code
       is done. */
    start    : ORIGIN = 0x40001000, LENGTH = 32K
    main     : ORIGIN = 0x40009000, LENGTH = 140K - 8
    /* `ams-pack` writes the hashes of the training programs. */
    hashes   : ORIGIN = 0x4002BFF8, LENGTH = 8
    /* Three programs that run at the same address, 80 KiB for each. Only the
       file has them here. The first one of upstream is a part of this program. */
    overlays : ORIGIN = 0x4002C000, LENGTH = 240K
}

SECTIONS
{
    .start :
    {
        KEEP(*(.start))
        . = ORIGIN(start) + LENGTH(start) - 1;
        BYTE(0)
    } >start =0

    .text :
    {
        /* This runs while other programs overwrite the memory at 0x40010000. */
        KEEP(*(.text.reboot))
        __reboot_end = .;
        *(.text .text.*)
    } >main

    .rodata : { *(.rodata .rodata.*) } >main
    .data : { *(.data .data.* .got .got.*) } >main

    /* A part of the image, so nothing has to clear it. */
    .bss (NOLOAD) : { *(.bss .bss.* COMMON) } >main

    .hashes : { KEEP(*(.hashes)) } >hashes

    .overlays : { KEEP(*(.overlays)) } >overlays

    ASSERT(__reboot_end <= 0x40010000, "the reboot overwrites itself")

    /DISCARD/ : { *(.eh_frame .eh_frame_hdr .ARM.exidx .ARM.exidx.* .comment .note .note.*) }
}
