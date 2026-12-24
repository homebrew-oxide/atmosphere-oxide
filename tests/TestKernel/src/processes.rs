// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Another process, with its exceptions and its debugger.

use core::arch::global_asm;
use core::{ptr, slice};

use ams_svc_user::{
    ContinueFlag, CreateProcessParameter, CreateProcessParameterFlag, DebugException, DebugInfo,
    Handle, InitialProcessIdRangeInfo, MemoryPermission, OwnedHandle, ProcessInfoType,
    ProcessState, SpecificException, SystemInfoType, ThreadContextFlag, aarch64,
    break_debug_process, continue_debug_event, create_process, debug_active_process, debug_event,
    debug_thread_context, flush_data_cache, map_process_memory, process_id, process_info,
    process_list, read_debug_process_memory, reset_signal, set_debug_thread_context,
    set_process_memory_permission, sleep_thread, start_process, system_info,
    terminate_debug_process, terminate_process, unmap_process_memory, wait_synchronization_single,
    write_debug_process_memory,
};
use ams_test_harness::{case, check};

use crate::util::{Area, MILLISECOND, PAGE_SIZE, PRIORITY, SECOND, wait_until};

/// Where the code of the other process is in its address space.
const CODE_ADDRESS: u64 = 0x800_0000;

const STACK_SIZE: u32 = 0x4000;

/// What the first thread has in x20 after its exception.
const HANDLED: u64 = 0x55;

global_asm!(
    ".global test_child_start",
    "test_child_start:",
    // An exception also starts here, with its type in x0 and the details at x1.
    "cbnz x0, 3f",
    "udf #0x33",
    "cmp x20, #{handled}",
    "b.ne 5f",
    "adr x21, 4f",
    // Starts another thread. It has the lower end of the same stack.
    "mov w0, #0",
    "adr x1, 2f",
    "mov x2, #0",
    "mov x3, sp",
    "sub x3, x3, #0x800",
    "mov w4, #{priority}",
    "mov w5, #2",
    "svc #0x08",
    "cbnz w0, 5f",
    "mov w0, w1",
    "svc #0x09",
    "cbnz w0, 5f",
    "mov x23, #0",
    ".global test_child_loop",
    "test_child_loop:",
    "add x23, x23, #1",
    "add x24, x24, #1",
    "add x25, x25, #1",
    "b test_child_loop",
    "2:",
    "mov x0, #0x10000",
    "svc #0x0B",
    "b 2b",
    // Continues behind the instruction.
    "3:",
    "ldr x2, [x1, #{pc}]",
    "add x2, x2, #4",
    "str x2, [x1, #{pc}]",
    "mov x20, #{handled}",
    "mov w0, #0",
    "svc #0x28",
    "4: .ascii \"text\"",
    "5:",
    "svc #0x07",
    ".global test_child_end",
    "test_child_end:",
    handled = const HANDLED,
    priority = const PRIORITY + 1,
    pc = const core::mem::offset_of!(aarch64::ExceptionInfo, pc),
);

#[allow(unsafe_code)]
unsafe extern "C" {
    static test_child_start: u8;
    static test_child_loop: u8;
    static test_child_end: u8;
}

/// Returns the code, and where its loop starts.
fn child_code() -> (&'static [u8], usize) {
    let start = &raw const test_child_start;
    let size = (&raw const test_child_end).addr() - start.addr();
    let loop_offset = (&raw const test_child_loop).addr() - start.addr();
    // SAFETY: The symbols are in one piece of code, in this order.
    #[allow(unsafe_code)]
    let code = unsafe { slice::from_raw_parts(start, size) };
    (code, loop_offset)
}

/// What the process may do, in the format of the kernel.
const fn capabilities() -> [u32; 6] {
    const fn calls(group: u32, calls: &[u32]) -> u32 {
        let mut word = group << 29 | 0xF;
        let mut index = 0;
        while index < calls.len() {
            word |= 1 << (calls[index] - 24 * group + 5);
            index += 1;
        }
        word
    }
    let (first_core, last_core, highest_priority, lowest_priority) = (0, 3, 24, 63);
    [
        last_core << 24 | first_core << 16 | highest_priority << 10 | lowest_priority << 4 | 0x7,
        // ExitProcess, CreateThread, StartThread, ExitThread and SleepThread.
        calls(0, &[0x07, 0x08, 0x09, 0x0A, 0x0B]),
        // ReturnFromException.
        calls(1, &[0x28]),
        // The version 3.0 of the kernel.
        0x60 << 15 | 0x3FFF,
        // 64 handles.
        64 << 16 | 0x7FFF,
        // Debuggers may attach.
        1 << 17 | 0xFFFF,
    ]
}

/// Creates a process that does not run yet.
#[allow(unsafe_code)]
fn create_child() -> OwnedHandle {
    const SIZE: u64 = PAGE_SIZE as u64;
    let parameter = CreateProcessParameter {
        name: *b"TestChild\0\0\0",
        version: 1,
        program_id: 0x0100_0000_0000_C1D0,
        code_address: CODE_ADDRESS,
        code_num_pages: 1,
        flags: CreateProcessParameterFlag::IS_64_BIT
            | CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39
            | CreateProcessParameterFlag::POOL_PARTITION_SYSTEM,
        resource_limit: Handle::INVALID,
        system_resource_num_pages: 0,
    };
    let child = create_process(&parameter, &capabilities()).expect("a process");
    let window = Area::new(PAGE_SIZE);
    let (code, _) = child_code();
    // SAFETY: The addresses are free, and the other process does not run yet.
    let result = unsafe { map_process_memory(window.address(), child.raw(), CODE_ADDRESS, SIZE) };
    result.expect("the memory of the process");
    // SAFETY: Only the window uses this memory, and a page has enough space.
    unsafe { ptr::copy_nonoverlapping(code.as_ptr(), window.address(), code.len()) };
    // SAFETY: The window is mapped.
    let result = unsafe { flush_data_cache(window.address(), PAGE_SIZE) };
    check!(result.is_ok());
    // SAFETY: Nothing refers to the memory any more.
    let result = unsafe { unmap_process_memory(window.address(), child.raw(), CODE_ADDRESS, SIZE) };
    check!(result.is_ok());
    let access = MemoryPermission::READ_EXECUTE;
    // SAFETY: The process does not run yet.
    let result = unsafe { set_process_memory_permission(child.raw(), CODE_ADDRESS, SIZE, access) };
    check!(result.is_ok());
    child
}

fn is_in_state(process: &OwnedHandle, state: ProcessState) -> bool {
    process_info(process.raw(), ProcessInfoType::PROCESS_STATE) == Ok(state.0.into())
}

/// A debugger of a process.
struct Debugger(OwnedHandle);

impl Debugger {
    fn next_event(&self) -> DebugInfo {
        check!(wait_synchronization_single(self.0.raw(), SECOND).is_ok());
        let event = debug_event(self.0.raw()).expect("an event");
        event.info().expect("a known event")
    }

    /// Lets all threads run except one.
    fn continue_without(&self, thread_id: u64) {
        let flags = ContinueFlag::EXCEPTION_HANDLED
            | ContinueFlag::ENABLE_EXCEPTION_EVENT
            | ContinueFlag::CONTINUE_OTHERS;
        check!(continue_debug_event(self.0.raw(), flags, &[thread_id]).is_ok());
    }

    fn context(&self, thread_id: u64) -> aarch64::ThreadContext {
        debug_thread_context(self.0.raw(), thread_id, ThreadContextFlag::ALL).expect("a context")
    }

    #[allow(unsafe_code)]
    fn set_context(
        &self,
        thread_id: u64,
        context: &aarch64::ThreadContext,
        groups: ThreadContextFlag,
    ) {
        // SAFETY: The process only counts, so it can continue with any numbers.
        let result = unsafe { set_debug_thread_context(self.0.raw(), thread_id, context, groups) };
        check!(result.is_ok());
    }
}

fn initial_processes_have_the_first_identifiers() {
    let limit = |which: InitialProcessIdRangeInfo| {
        let kind = SystemInfoType::INITIAL_PROCESS_ID_RANGE;
        system_info(kind, Handle::INVALID, which.0).expect("an identifier")
    };
    let initial =
        limit(InitialProcessIdRangeInfo::MINIMUM)..=limit(InitialProcessIdRangeInfo::MAXIMUM);
    let own = process_id(Handle::CURRENT_PROCESS).expect("an identifier");
    check!(*initial.start() == 1 && initial.contains(&own));

    let child = create_child();
    let id = process_id(child.raw()).expect("an identifier");
    check!(id > 0x50 && !initial.contains(&id));
    let mut ids = [0; 0x50];
    let count = process_list(&mut ids).unwrap_or(0);
    let last = ids[..count].iter().filter(|id| **id <= 0x50).max();
    check!(last.is_some_and(|last| last <= initial.end()));
}

#[allow(unsafe_code)]
fn debuggers_control_a_process() {
    /// The instruction that is only for debuggers.
    const BREAK_POINT: u32 = 0xE7FF_FFFF;
    /// Stands for a core that runs no thread of the process.
    const NO_THREAD: u64 = u64::MAX;
    let loop_address = CODE_ADDRESS + child_code().1 as u64;

    let child = create_child();
    let id = process_id(child.raw()).expect("an identifier");
    let mut ids = [0; 0x50];
    let count = process_list(&mut ids).unwrap_or(0);
    check!(ids[..count].contains(&id));
    check!(is_in_state(&child, ProcessState::CREATED));
    check!(start_process(child.raw(), PRIORITY, 1, STACK_SIZE).is_ok());
    sleep_thread(20 * MILLISECOND);
    check!(is_in_state(&child, ProcessState::RUNNING));

    // The debugger first gets events for what is there already.
    let debugger = Debugger(debug_active_process(id).expect("a debugger"));
    let mut threads = [0; 2];
    let mut num_threads = 0;
    loop {
        match debugger.next_event() {
            DebugInfo::CreateProcess {
                process_id, name, ..
            } => {
                check!(process_id == id && name.starts_with(b"TestChild"));
            }
            DebugInfo::CreateThread { thread_id, .. } => {
                if let Some(slot) = threads.get_mut(num_threads) {
                    *slot = thread_id;
                }
                num_threads += 1;
            }
            DebugInfo::Exception { specific, .. } => {
                check!(specific.kind() == DebugException::DEBUGGER_ATTACHED);
                break;
            }
            _ => {
                check!(false);
            }
        }
    }
    check!(num_threads == 2);
    let [counting, sleeping] = threads;

    let context = debugger.context(counting);
    check!((loop_address..loop_address + 16).contains(&context.pc));
    check!(context.r[20] == HANDLED);
    let mut text = [0; 4];
    check!(read_debug_process_memory(&mut text, debugger.0.raw(), context.r[21]).is_ok());
    check!(&text == b"text");

    debugger.continue_without(sleeping);
    sleep_thread(5 * MILLISECOND);
    check!(break_debug_process(debugger.0.raw()).is_ok());
    // The only thread that runs is on core 1.
    let active_thread_ids = [NO_THREAD, counting, NO_THREAD, NO_THREAD];
    let specific = SpecificException::DebuggerBreak { active_thread_ids };
    check!(
        debugger.next_event()
            == DebugInfo::Exception {
                address: 0,
                specific
            }
    );
    let mut context = debugger.context(counting);
    check!(context.r[23] > 1000);

    // One step for each instruction of the loop, and two more.
    context.r[23] = 5;
    context.pc = loop_address;
    let groups = ThreadContextFlag::GENERAL | ThreadContextFlag::CONTROL;
    debugger.set_context(
        counting,
        &context,
        groups | ThreadContextFlag::SET_SINGLE_STEP,
    );
    for step in 1..=6 {
        debugger.continue_without(sleeping);
        let info = debugger.next_event();
        check!(matches!(
            info,
            DebugInfo::Exception {
                specific: SpecificException::BreakPoint { .. },
                ..
            }
        ));
        let context = debugger.context(counting);
        check!(context.pc == loop_address + step % 4 * 4);
        check!(context.r[23] == if step >= 5 { 7 } else { 6 });
        debugger.set_context(counting, &context, ThreadContextFlag::SET_SINGLE_STEP);
    }
    debugger.set_context(counting, &context, ThreadContextFlag::CLEAR_SINGLE_STEP);

    let code = BREAK_POINT.to_le_bytes();
    let address = loop_address + 8;
    // SAFETY: The process stops there and does not run again.
    let result = unsafe { write_debug_process_memory(debugger.0.raw(), &code, address) };
    check!(result.is_ok());
    debugger.continue_without(sleeping);
    let specific = SpecificException::UndefinedInstruction {
        instruction: BREAK_POINT,
    };
    check!(debugger.next_event() == DebugInfo::Exception { address, specific });

    check!(terminate_debug_process(debugger.0.raw()).is_ok());
    drop(debugger);
    check!(wait_until(|| is_in_state(&child, ProcessState::TERMINATED)));
}

fn processes_end() {
    for _ in 0..20 {
        let child = create_child();
        check!(start_process(child.raw(), PRIORITY + 2, 3, STACK_SIZE).is_ok());
        // The start is a change of the state, too.
        check!(wait_synchronization_single(child.raw(), SECOND).is_ok());
        check!(reset_signal(child.raw()).is_ok());
        sleep_thread(MILLISECOND);
        check!(terminate_process(child.raw()).is_ok());
        check!(wait_until(|| is_in_state(&child, ProcessState::TERMINATED)));
    }
}

pub fn run() {
    case(
        "Initial processes have the first identifiers",
        initial_processes_have_the_first_identifiers,
    );
    case("Debuggers control a process", debuggers_control_a_process);
    case("Processes end at any time", processes_end);
}
