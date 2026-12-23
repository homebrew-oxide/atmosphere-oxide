// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the debugger of a process gets to know. Nothing can attach one yet.

use ams_kern_arch::exception::ExceptionContext;
use ams_results::Result;
use ams_svc::DebugException;

/// Tells the debugger of the current process about an exception, and waits for its
/// answer. Without a debugger this is a success.
#[doc(alias = "OnDebugEvent")]
pub fn report_exception(_exception: DebugException, _parameters: [u64; 2]) -> Result {
    Ok(())
}

/// Returns whether an instruction is the one with which debuggers stop a process.
pub fn is_break_instruction(instruction: u32, context: &ExceptionContext) -> bool {
    const AARCH64: u32 = 0xE7FF_FFFF;
    const AARCH32: u32 = 0xE7FF_DEFE;
    const THUMB: u32 = 0xB68E;
    instruction
        == match (context.is_64_bit(), context.is_thumb()) {
            (true, _) => AARCH64,
            (false, false) => AARCH32,
            (false, true) => THUMB,
        }
}
