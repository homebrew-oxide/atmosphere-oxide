// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Answers to the calls for the secure monitor on the `virt` board of QEMU.
//!
//! The board has no monitor, so this says what the one of a console for developers
//! would. QEMU itself starts and stops the cores.

use core::arch::asm;
use core::array;

use super::timer;

/// The functions for processes.
mod user {
    pub const SET_CONFIG: u64 = 0xC300_0401;
    pub const GET_CONFIG: u64 = 0xC300_0002;
    pub const GENERATE_RANDOM_BYTES: u64 = 0xC300_0006;
}

const GET_CONFIG: u64 = 0xC300_0004;
const GENERATE_RANDOM_BYTES: u64 = 0xC300_0005;
const SHOW_ERROR: u64 = 0xC300_0006;
const CONFIGURE_CARVEOUT: u64 = 0xC300_0007;
const READ_WRITE_REGISTER: u64 = 0xC300_0008;
const SET_CONFIG: u64 = 0xC300_0409;

const SUSPEND_CORE: u64 = 0xC400_0001;
const STOP_CORE: u64 = 0x8400_0002;
const START_CORE: u64 = 0xC400_0003;
#[doc(alias = "PsciFunction_SystemOff")]
const TURN_OFF: u64 = 0x8400_0008;
#[doc(alias = "PsciFunction_SystemReset")]
const RESTART: u64 = 0x8400_0009;

const NEEDS_RESTART: u64 = 65001;
const NEEDS_SHUTDOWN: u64 = 65002;

const NOT_IMPLEMENTED: u64 = 1;

/// Returns a setting of the console.
fn setting(item: u64) -> Option<u64> {
    const DISABLES_PROGRAM_VERIFICATION: u64 = 1;
    const MEMORY_MODE: u64 = 10;
    const IS_DEBUG_MODE: u64 = 11;
    const KERNEL_CONFIGURATION: u64 = 12;
    const LOG_CONFIGURATION: u64 = 65009;
    match item {
        DISABLES_PROGRAM_VERIFICATION | IS_DEBUG_MODE => Some(1),
        // 4 GiB.
        MEMORY_MODE => Some(1),
        // Handlers for exceptions in processes, and more threads.
        KERNEL_CONFIGURATION => Some(1 << 1 | 1 << 3),
        // The first serial port.
        LOG_CONFIGURATION => Some(0),
        _ => None,
    }
}

/// Returns numbers that are different each time, but not secret.
fn random_numbers() -> [u64; 7] {
    let mut state = timer::tick() as u64;
    array::from_fn(|_| {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mixed = (state ^ state >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mixed = (mixed ^ mixed >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ mixed >> 31
    })
}

/// Calls the firmware of the board, which only changes the first register.
///
/// # Safety
///
/// As for [`call`].
unsafe fn call_firmware(registers: &mut [u64; 8]) {
    let [x0, x1, x2, x3, ..] = registers;
    // SAFETY: The caller promises that the function is fine to call.
    unsafe {
        asm!("hvc #0", inout("x0") *x0, in("x1") *x1, in("x2") *x2, in("x3") *x3, options(nostack));
    }
}

/// Answers like the secure monitor.
///
/// # Safety
///
/// The function must not change memory that belongs to something else, and
/// interrupts must be disabled.
#[doc(alias = "SecureMonitorCall")]
pub unsafe fn call<const ID: u16>(registers: &mut [u64; 8]) {
    let [function, argument, ..] = *registers;
    let is_user = ID == 0;
    let of_firmware = match (is_user, function) {
        (false, SUSPEND_CORE | STOP_CORE | START_CORE) => Some(function),
        (false, SHOW_ERROR) => Some(TURN_OFF),
        (false, SET_CONFIG) | (true, user::SET_CONFIG) if argument == NEEDS_RESTART => {
            Some(RESTART)
        }
        (false, SET_CONFIG) | (true, user::SET_CONFIG) if argument == NEEDS_SHUTDOWN => {
            Some(TURN_OFF)
        }
        _ => None,
    };
    if let Some(function) = of_firmware {
        registers[0] = function;
        // SAFETY: The caller promises that the core can start or stop, or expects that
        // the whole board does.
        return unsafe { call_firmware(registers) };
    }

    let one = |value| [value, 0, 0, 0, 0, 0, 0];
    let answer = match (is_user, function) {
        (false, GET_CONFIG) | (true, user::GET_CONFIG) => setting(argument).map(one),
        (false, GENERATE_RANDOM_BYTES) | (true, user::GENERATE_RANDOM_BYTES) => {
            Some(random_numbers())
        }
        (false, CONFIGURE_CARVEOUT) => Some(one(0)),
        // There is no memory controller, so nothing listens to the registers. One tells
        // the size of the memory in mebibytes.
        (false, READ_WRITE_REGISTER) if argument == 0x7001_9050 => Some(one(4096)),
        (false, READ_WRITE_REGISTER) => Some(one(0)),
        _ => None,
    };
    let (status, data) = answer.map_or((NOT_IMPLEMENTED, [0; 7]), |data| (0, data));
    registers[0] = status;
    registers[1..].copy_from_slice(&data);
}
