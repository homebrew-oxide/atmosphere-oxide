// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::Result;
use ams_svc::{DebugThreadParam, Handle, ThreadContextFlag};
use ams_svc_user::{debug_thread_context, debug_thread_param, read_debug_process_memory};

use crate::Target;

/// A process, given by its debug handle.
#[derive(Clone, Copy, Debug)]
pub struct DebuggedProcess(pub Handle);

impl Target for DebuggedProcess {
    fn read(&self, address: u64, buffer: &mut [u8]) -> Result {
        read_debug_process_memory(buffer, self.0, address)
    }

    fn argument_and_stack_pointer(&self, thread_id: u64, is_64_bit: bool) -> Result<(u64, u64)> {
        const STACK_POINTER_32: usize = 13;

        let groups = ThreadContextFlag::GENERAL | ThreadContextFlag::CONTROL;
        let context = debug_thread_context(self.0, thread_id, groups)?;
        let stack_pointer = match is_64_bit {
            true => context.sp,
            false => context.r[STACK_POINTER_32],
        };
        Ok((context.r[0], stack_pointer))
    }

    fn priority(&self, thread_id: u64) -> Result<u32> {
        let (_, priority) = debug_thread_param(self.0, thread_id, DebugThreadParam::PRIORITY)?;
        Ok(priority)
    }
}
