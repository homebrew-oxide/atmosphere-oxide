// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// Why a program stopped, with the numbers of GDB.
#[doc(alias = "GdbSignal")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Signal {
    #[default]
    None = 0,
    Interrupt = 2,
    IllegalInstruction = 4,
    BreakpointTrap = 5,
    EmulationTrap = 7,
    ArithmeticException = 8,
    Killed = 9,
    BusError = 10,
    SegmentationFault = 11,
    BadSystemCall = 12,
}
