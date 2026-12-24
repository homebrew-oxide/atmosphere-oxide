// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What a debugger sees of the process that crashed.

use alloc::vec::Vec;

use ams_fatal::{Architecture, STACK_TRACE_DEPTH_MAX, aarch64};
use ams_results::{Error, Result};
use ams_svc::aarch64::ThreadContext;
use ams_svc::{
    CreateProcessParameterFlag, DebugInfo, DebugThreadParam, Handle, MemoryPermission, MemoryState,
    ThreadContextFlag, ThreadState,
};
use ams_svc_user::{
    debug_active_process, debug_event, debug_thread_context, debug_thread_param,
    query_debug_process_memory, read_debug_process_memory, thread_list,
};
use bytemuck::Pod;
use nx_sf::cmif;
use nx_sf::hipc::{Message, Parsed};

use crate::crash::{Crash, DUMP_SIZE};

/// The instruction `svc 0x21`, with which a thread waits for the reply of a service.
#[doc(alias = "SvcSendSyncRequestInstruction")]
const SEND_SYNC_REQUEST: u32 = 0xD400_0421;

#[doc(alias = "MaxThreads")]
const THREAD_COUNT_MAX: usize = 0x60;

const REQUEST: u32 = 4;
const REQUEST_WITH_CONTEXT: u32 = 6;

/// A thread and its thread-local region.
struct Thread {
    id: u64,
    tls_address: u64,
}

fn read<T: Pod>(debug: Handle, address: u64) -> Result<T> {
    let mut value = T::zeroed();
    read_debug_process_memory(bytemuck::bytes_of_mut(&mut value), debug, address)?;
    Ok(value)
}

/// Returns whether a message reports `error` to `fatal:u`.
fn is_report(message: &Message, error: Result) -> bool {
    let parsed = Parsed::new(message);
    let meta = &parsed.meta;
    if !matches!(meta.message_type, REQUEST | REQUEST_WITH_CONTEXT)
        || !meta.send_pid
        || meta.num_send_statics != 0
        || meta.num_recv_statics != 0
        || meta.num_recv_buffers != 0
        || meta.num_exch_buffers != 0
        || meta.num_copy_handles != 0
        || meta.num_move_handles != 0
        || meta.num_data_words < 9
    {
        return false;
    }

    // Upstream does not skip the padding, so it only finds messages that have none.
    let start = cmif::aligned_data_start(parsed.layout.data_words);
    let Some(data) = message.get(start..start + 0x14) else {
        return false;
    };
    let [magic, version, command, _, raw_error] = bytemuck::pod_read_unaligned::<[u32; 5]>(data);
    let buffers = match command {
        0 | 1 => 0,
        2 => 1,
        _ => return false,
    };
    magic == cmif::IN_HEADER_MAGIC
        && version <= 1
        && meta.num_send_buffers == buffers
        && raw_error == Error::raw_result(error)
}

/// Returns the registers of a thread if it is waiting for an answer from this program.
#[doc(alias = "IsThreadFatalCaller")]
fn context_of_caller(debug: Handle, thread: &Thread, error: Result) -> Option<ThreadContext> {
    let (_, state) = debug_thread_param(debug, thread.id, DebugThreadParam::STATE).ok()?;
    if !matches!(
        ThreadState(state),
        ThreadState::WAITING | ThreadState::RUNNING
    ) {
        return None;
    }
    let context = debug_thread_context(debug, thread.id, ThreadContextFlag::ALL).ok()?;
    if read::<u32>(debug, context.pc) != Ok(SEND_SYNC_REQUEST) {
        return None;
    }
    let message = read(debug, thread.tls_address).ok()?;
    is_report(&message, error).then_some(context)
}

/// Returns the start of the program module with an address, if there is code at the address.
#[doc(alias = "TryGuessBaseAddress")]
fn module_start(debug: Handle, address: u64) -> Option<u64> {
    let (mut info, _) = query_debug_process_memory(debug, address).ok()?;
    if info.permission != MemoryPermission::READ_EXECUTE {
        return None;
    }
    // Unmapped memory comes before the first module.
    while info.state != MemoryState::FREE {
        let before = info.base_address.checked_sub(4)?;
        (info, _) = query_debug_process_memory(debug, before).ok()?;
    }
    Some(info.base_address + info.size)
}

/// Follows the frame pointers from one caller to the next.
fn read_stack_trace(debug: Handle, mut frame: u64) -> Vec<u64> {
    let mut stack_trace = Vec::new();
    while stack_trace.len() < STACK_TRACE_DEPTH_MAX && frame != 0 && frame.is_multiple_of(0x10) {
        let Ok([next, return_address]) = read::<[u64; 2]>(debug, frame) else {
            break;
        };
        stack_trace.push(return_address);
        frame = next;
    }
    stack_trace
}

/// Adds what the kernel knows about the process that reported `error`. If something is missing,
/// the crash keeps what it had.
#[doc(alias = "TryCollectDebugInformation")]
pub fn collect(crash: &mut Crash, error: Result, process_id: u64) {
    // This fails if the program reports an error of its own.
    let Ok(debug) = debug_active_process(process_id) else {
        return;
    };
    let debug = debug.raw();

    let mut has_process = false;
    let mut threads = Vec::with_capacity(THREAD_COUNT_MAX);
    while let Ok(event) = debug_event(debug) {
        match event.info() {
            Some(DebugInfo::CreateProcess { name, flags, .. }) => {
                let flags = CreateProcessParameterFlag::from_bits_retain(flags);
                crash.cpu_context.architecture =
                    match flags.contains(CreateProcessParameterFlag::IS_64_BIT) {
                        true => Architecture::AARCH64,
                        false => Architecture::AARCH32,
                    };
                crash.process_name = name;
                has_process = true;
            }
            Some(DebugInfo::CreateThread {
                thread_id,
                tls_address,
            }) if threads.len() < THREAD_COUNT_MAX => threads.push(Thread {
                id: thread_id,
                tls_address,
            }),
            _ => {}
        }
    }
    // Nothing more is known about 32-bit programs.
    if !has_process || crash.cpu_context.architecture == Architecture::AARCH32 {
        return;
    }

    let mut ids = [0; THREAD_COUNT_MAX];
    let Ok(count) = thread_list(&mut ids, debug) else {
        return;
    };
    let mut callers = ids[..count.min(THREAD_COUNT_MAX)].iter().filter_map(|id| {
        let thread = threads.iter().find(|thread| thread.id == *id)?;
        Some((thread, context_of_caller(debug, thread, error)?))
    });
    let Some((thread, context)) = callers.next() else {
        return;
    };

    let cpu_context = crash.cpu_context.aarch64_mut();
    cpu_context.set(aarch64::Register::Fp, context.fp);
    cpu_context.set(aarch64::Register::Lr, context.lr);
    cpu_context.set(aarch64::Register::Sp, context.sp);
    cpu_context.set(aarch64::Register::Pc, context.pc);

    let stack_trace = read_stack_trace(debug, context.fp);
    cpu_context.stack_trace[..stack_trace.len()].copy_from_slice(&stack_trace);
    cpu_context.stack_trace_size = stack_trace.len() as u32;

    for size in (0x10..=DUMP_SIZE).rev().step_by(0x10) {
        let dump = &mut crash.stack_dump[..size];
        if read_debug_process_memory(dump, debug, context.sp).is_ok() {
            crash.stack_dump_address = context.sp;
            crash.stack_dump_size = size;
            break;
        }
    }

    match read_debug_process_memory(&mut crash.tls_dump, debug, thread.tls_address) {
        Ok(()) => crash.tls_address = thread.tls_address,
        Err(_) => crash.tls_dump = [0xCC; DUMP_SIZE],
    }

    let base_address = [context.pc, context.lr]
        .into_iter()
        .chain(stack_trace)
        .find_map(|address| module_start(debug, address));
    crash.cpu_context.aarch64_mut().base_address = base_address.unwrap_or(0);
}
