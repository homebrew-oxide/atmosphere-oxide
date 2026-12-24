// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What a core gets when it starts.

use core::mem::offset_of;

use crate::cpu;

/// The values for a core whose memory management unit is off. The code that it runs
/// first gets the physical address of this.
#[doc(alias = "KInitArguments")]
#[derive(Clone, Copy, Debug, Default)]
#[repr(C, align(64))]
pub struct StartArguments {
    #[doc(alias = "cpuactlr")]
    pub auxiliary_control: u64,
    #[doc(alias = "cpuectlr")]
    pub extended_control: u64,
    #[doc(alias = "sp")]
    pub stack: u64,
    /// The function that runs when the kernel is mapped.
    #[doc(alias = "entrypoint")]
    pub entry: u64,
    pub argument: u64,
}

const _: () = assert!(size_of::<StartArguments>() == 64);
const _: () = assert!(offset_of!(StartArguments, auxiliary_control) == 0x00);
const _: () = assert!(offset_of!(StartArguments, extended_control) == 0x08);
const _: () = assert!(offset_of!(StartArguments, stack) == 0x10);
const _: () = assert!(offset_of!(StartArguments, entry) == 0x18);
const _: () = assert!(offset_of!(StartArguments, argument) == 0x20);

impl StartArguments {
    pub const EMPTY: Self = Self {
        auxiliary_control: 0,
        extended_control: 0,
        stack: 0,
        entry: 0,
        argument: 0,
    };

    /// Returns the arguments for a core that works like the current one.
    pub fn new(stack: u64, entry: u64, argument: u64) -> Self {
        let (auxiliary_control, extended_control) = cpu::implementation_controls();
        Self {
            auxiliary_control,
            extended_control,
            stack,
            entry,
            argument,
        }
    }
}
