/* SPDX-License-Identifier: GPL-2.0-only */
/* Copyright (c) Atmosphère-NX */

ENTRY(_start)

PHDRS
{
    code PT_LOAD FLAGS(5);
    constants PT_LOAD FLAGS(4);
    data PT_LOAD FLAGS(6);
    dynamic PT_DYNAMIC;
}

SECTIONS
{
    . = 0;

    .text :
    {
        KEEP(*(.text.start))
        *(.text .text.*)
        . = ALIGN(8);
    } :code

    . = ALIGN(0x1000);
    __rodata_start = .;

    /* The page that stays mapped where it is. A core starts there. */
    .start_page :
    {
        KEEP(*(.start_page))
        . = ALIGN(0x1000);
    } :constants
    ASSERT(SIZEOF(.start_page) == 0x1000, "the start code does not fit into its page")
    ASSERT(metadata_end - metadata == 0x48, "the metadata has another size")

    .rodata :
    {
        *(.rodata .rodata.*)
        *(.data.rel.ro .data.rel.ro.*)
        *(.got .got.*)
        . = ALIGN(8);
    } :constants

    /* The loader does not call these, and neither does the kernel. */
    .init_array :
    {
        __init_array_start = .;
        KEEP(*(.init_array .init_array.*))
        __init_array_end = .;
    } :constants
    ASSERT(SIZEOF(.init_array) == 0, "the kernel has code to run before it starts")

    .dynamic : { *(.dynamic) } :constants :dynamic
    .dynsym : { *(.dynsym) } :constants
    .dynstr : { *(.dynstr) } :constants
    .hash : { *(.hash) } :constants
    .gnu.hash : { *(.gnu.hash) } :constants

    . = ALIGN(0x1000);
    __data_start = .;

    .data :
    {
        *(.data .data.*)
        . = ALIGN(8);
    } :data

    /* The loader reads the relocations and then clears their memory, so they count
       as memory without data. */
    __bss_start = .;
    .rela.dyn : { *(.rela.*) } :data

    .bss (NOLOAD) :
    {
        *(.bss .bss.* COMMON)
        . = ALIGN(0x1000);
    } :data
    __bss_end = .;

    /DISCARD/ : { *(.eh_frame .eh_frame_hdr .comment .note .note.*) }
}
