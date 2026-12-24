/* SPDX-License-Identifier: GPL-2.0-only */
/* Copyright (c) Atmosphère-NX */

ENTRY(_start)

SECTIONS
{
    . = 0x800D0000;

    .text :
    {
        KEEP(*(.text.start))
        *(.text .text.*)
        . = ALIGN(8);
    }

    .rodata :
    {
        *(.rodata .rodata.*)
        . = ALIGN(8);
    }

    .data :
    {
        *(.data .data.* .got .got.*)
        . = ALIGN(8);
    }

    .bss :
    {
        . = ALIGN(8);
        lds_bss_start = .;
        *(.bss .bss.* COMMON)
        . = ALIGN(8);
        lds_bss_end = .;
    }

    /* The stack of EL2. */
    . = ALIGN(16);
    . += 64K;
    el2_stack_end = .;

    /* The end of what belongs to EL2. */
    . = ALIGN(512);
    lds_el2_thermo_end = .;

    /* The stack of EL1. */
    . += 64K;
    el1_stack_end = .;
    lds_thermo_end = .;

    /DISCARD/ : { *(.dynstr .dynamic .plt .interp .gnu.*) }
}
