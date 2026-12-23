// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Break points that stop nothing. A test can read what was set.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::{Mutex, PoisonError};

/// The indices of the last registers of each kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastRegisters {
    pub break_point: u32,
    pub watch_point: u32,
    /// One less than the number of break points at the end that can compare the
    /// process.
    pub context_aware: u32,
}

/// The control and the value of each register.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Registers {
    pub break_points: [(u64, u64); 16],
    pub watch_points: [(u64, u64); 16],
}

static REGISTERS: Mutex<Registers> = Mutex::new(Registers {
    break_points: [(0, 0); 16],
    watch_points: [(0, 0); 16],
});
static IS_STEPPING: AtomicBool = AtomicBool::new(false);

/// Returns the values for the processor of the console.
pub fn last_registers() -> LastRegisters {
    LastRegisters {
        break_point: 5,
        watch_point: 3,
        context_aware: 1,
    }
}

pub fn set_break_point(index: u32, control: u64, value: u64) {
    let mut registers = REGISTERS.lock().unwrap_or_else(PoisonError::into_inner);
    registers.break_points[index as usize] = (control, value);
}

pub fn set_watch_point(index: u32, control: u64, value: u64) {
    let mut registers = REGISTERS.lock().unwrap_or_else(PoisonError::into_inner);
    registers.watch_points[index as usize] = (control, value);
}

pub fn set_single_step(is_enabled: bool) {
    IS_STEPPING.store(is_enabled, SeqCst);
}

pub fn registers() -> Registers {
    *REGISTERS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn is_stepping() -> bool {
    IS_STEPPING.load(SeqCst)
}
