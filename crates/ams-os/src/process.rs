// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the kernel knows about processes.

use ams_results::Result;
use ams_svc::{Handle, InfoType, ProgramId, Tick};
use ams_svc_user::{info, process_id};

use crate::expect_success;

/// Returns the ID of this process.
#[doc(alias = "GetCurrentProcessId")]
pub fn current_process_id() -> u64 {
    expect_success(process_id(Handle::CURRENT_PROCESS))
}

/// Returns the ID of the program that a process runs.
#[doc(alias = "GetProgramId")]
pub fn program_id(process: Handle) -> Result<ProgramId> {
    info(InfoType::PROGRAM_ID, process, 0)
}

/// Returns the ID of this program.
#[doc(alias = "GetCurrentProgramId")]
pub fn current_program_id() -> ProgramId {
    expect_success(program_id(Handle::CURRENT_PROCESS))
}

/// Returns how long the current core has done nothing.
///
/// # Panics
///
/// Panics in the simulation, which has no such number.
#[doc(alias = "GetIdleTickCount")]
pub fn idle_tick_count() -> Tick {
    let current_core = u64::MAX;
    let ticks = info(InfoType::IDLE_TICK_COUNT, Handle::INVALID, current_core);
    Tick(expect_success(ticks).cast_signed())
}

/// \[11.0.0+\] Returns how many more threads the process can create.
///
/// # Panics
///
/// Panics in the simulation, which has no limit.
#[doc(alias = "GetFreeThreadCount")]
pub fn free_thread_count() -> u64 {
    expect_success(info(
        InfoType::FREE_THREAD_COUNT,
        Handle::CURRENT_PROCESS,
        0,
    ))
}
