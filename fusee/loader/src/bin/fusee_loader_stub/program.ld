/* SPDX-License-Identifier: GPL-2.0-only */
/* Copyright (c) Atmosphère-NX */

ENTRY(_start)

MEMORY
{
    /* Where the boot ROM or another program puts this one. */
    image : ORIGIN = 0x40010000, LENGTH = 160K
    /* Behind the memory of the boot loader. */
    stub  : ORIGIN = 0x4003D000, LENGTH = 4K
}

SECTIONS
{
    .start :
    {
        KEEP(*(.start))
        . = ALIGN(32);
    } >image

    .payload :
    {
        KEEP(*(.payload))
        . = ALIGN(32);
    } >image

    .stub :
    {
        __stub_start = .;
        *(.text .text.*)
        *(.rodata .rodata.*)
        *(.data .data.* .got .got.*)
        . = ALIGN(32);
        __stub_end = .;
    } >stub AT>image
    __stub_load = LOADADDR(.stub);
    __image_size = __stub_load + SIZEOF(.stub) - ORIGIN(image);

    .bss (NOLOAD) : { *(.bss .bss.* COMMON) } >stub
    ASSERT(SIZEOF(.bss) == 0, "nothing clears the variables")

    /DISCARD/ : { *(.eh_frame .eh_frame_hdr .ARM.exidx .ARM.exidx.* .comment .note .note.*) }
}
