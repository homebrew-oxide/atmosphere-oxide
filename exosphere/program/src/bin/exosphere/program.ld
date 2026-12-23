/* SPDX-License-Identifier: GPL-2.0-only */
/* Copyright (c) Atmosphère-NX */

ENTRY(_start)

MEMORY
{
    /* Only tools read this. */
    header      : ORIGIN =         0x0, LENGTH = 0x40

    /* IRAM, which the loader fills and the monitor clears. */
    start       : ORIGIN =  0x40032000, LENGTH = 4K
    boot_keys   : ORIGIN =  0x40033000, LENGTH = 4K
    debug_code  : ORIGIN = 0x1F0150000, LENGTH = 16K

    /* The TZRAM. The code for the boot shares its memory with stacks. */
    boot_code   : ORIGIN = 0x1F01C0800, LENGTH = 6K
    vectors     : ORIGIN = 0x1F00C0000, LENGTH = 2K
    warm_start  : ORIGIN = 0x1F00C0800, LENGTH = 2K
    main        : ORIGIN = 0x1F00C1000, LENGTH = 44K
    configuration : ORIGIN = 0x1F01FA000, LENGTH = 0xFC0

    /* Where the parts are in the image. Behind the header, this is also where
       the loader puts the parts for the IRAM. */
    image       : ORIGIN =  0x40031FC0, LENGTH = 128K
}

SECTIONS
{
    .header :
    {
        QUAD(0xAAAAAAAAAAAAAAAA)
        QUAD(0xBBBBBBBBBBBBBBBB)
        QUAD(ORIGIN(start))
        QUAD(ORIGIN(start))
        QUAD(LOADADDR(.boot_code))
        QUAD(LOADADDR(.boot_code))
        QUAD(0xCCCCCCCCCCCCCCCC)
        QUAD(0xDDDDDDDDDDDDDDDD)
    } >header AT>image

    .start :
    {
        KEEP(*(.start))
        . = ORIGIN(start) + LENGTH(start) - 1;
        BYTE(0)
    } >start AT>image

    .boot_keys :
    {
        KEEP(*(.boot_keys))
        . = ORIGIN(boot_keys) + LENGTH(boot_keys) - 1;
        BYTE(0)
    } >boot_keys AT>image

    .debug_code :
    {
        . = ORIGIN(debug_code) + LENGTH(debug_code) - 1;
        BYTE(0)
    } >debug_code AT>image

    .boot_code :
    {
        KEEP(*(.boot.entry))
        *(.text.*exosphere_program4boot* .text.*9exosphere4boot*)
        *(.rodata.*exosphere_program4boot* .rodata.*9exosphere4boot*)
        . = ORIGIN(boot_code) + LENGTH(boot_code) - 1;
        BYTE(0)
    } >boot_code AT>image

    .vectors :
    {
        KEEP(*(.vectors))
        . = ORIGIN(vectors) + LENGTH(vectors);
    } >vectors AT>image

    .warm_start :
    {
        KEEP(*(.warm_start))
        . = ORIGIN(warm_start) + LENGTH(warm_start) - 1;
        BYTE(0)
    } >warm_start AT>image

    .text :
    {
        KEEP(*(.text.wake_entry))
        *(.text .text.*)
    } >main AT>image

    .rodata : { *(.rodata .rodata.*) } >main AT>image
    .data : { *(.data .data.* .got .got.*) } >main AT>image

    .configuration (NOLOAD) : { *(.bss.configuration) } >configuration

    .bss (NOLOAD) : ALIGN(16)
    {
        __bss_start = .;
        *(.bss .bss.* COMMON)
        . = ALIGN(16);
        __bss_end = .;
    } >main
    __bss_size = __bss_end - __bss_start;

    ASSERT(ADDR(.boot_code) == __boot_entry, "wrong address of the boot code")
    ASSERT(ADDR(.text) == __wake_entry, "wrong address of the main code")

    /DISCARD/ : { *(.eh_frame .eh_frame_hdr .comment .note .note.*) }
}
