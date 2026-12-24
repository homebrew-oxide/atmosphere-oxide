/* SPDX-License-Identifier: GPL-2.0-only */
/* Copyright (c) Atmosphère-NX */

ENTRY(_start)

PHDRS
{
    program PT_LOAD FLAGS(7);
    dynamic PT_DYNAMIC;
}

SECTIONS
{
    . = 0;

    .text :
    {
        KEEP(*(.text.start))
        *(.text .text.*)
    } :program

    .rodata : ALIGN(8)
    {
        *(.rodata .rodata.*)
        *(.data.rel.ro .data.rel.ro.*)
        *(.got .got.*)
    } :program

    .dynamic : { *(.dynamic) } :program :dynamic
    .dynsym : { *(.dynsym) } :program
    .dynstr : { *(.dynstr) } :program
    .hash : { *(.hash) } :program
    .gnu.hash : { *(.gnu.hash) } :program
    .rela.dyn : { *(.rela.*) } :program

    .data : ALIGN(8)
    {
        *(.data .data.*)
        . = ALIGN(8);
    } :program

    .bss (NOLOAD) : ALIGN(16)
    {
        __bss_start = .;
        *(.bss .bss.* COMMON)
        . = ALIGN(16);
        . += 0x1000;
        __stack_end = .;
        __bss_end = .;
    } :program

    /* Nothing would call them. */
    .init_array : { KEEP(*(.init_array .init_array.*)) }
    ASSERT(SIZEOF(.init_array) == 0, "the program has code to run before it starts")

    /DISCARD/ : { *(.eh_frame .eh_frame_hdr .comment .note .note.*) }
}
