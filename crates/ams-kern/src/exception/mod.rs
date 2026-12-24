// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What happens when a process enters the kernel: supervisor calls, interrupts
//! and exceptions.

use core::mem::offset_of;
use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::Relaxed;

use ams_kern_arch::exception::{ExceptionContext, ExceptionRegisters, ThreadFlags};
use ams_kern_arch::{SetOnce, cpu, debug as steps, user};
use ams_kern_base::thread::{self, ThreadControl, UserFrame};
use ams_kern_base::{interrupt, sched, slab};
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::capabilities::SvcSet;
use ams_results::{Result, svc};
use ams_svc::abi::Registers;
use ams_svc::memory_map::arm64::MEMORY_REGION_39_SIZE;
use ams_svc::{
    BreakPointType, DebugException, DebugInfo, ExceptionType, SpecificException, SvcId,
    ThreadLocalRegion, aarch32, aarch64,
};

use crate::debug::Event;
use crate::kernel::{self, Settings};
use crate::process::Process;
use crate::thread::Thread;
use crate::{current, debug, log};

pub mod permissions;
#[cfg(any(target_os = "none", target_os = "horizon"))]
pub mod vectors;

/// The supervisor calls by number, as [`ams_svc::call_wrappers!`] defines them.
#[derive(Debug)]
pub struct CallTable {
    pub calls_64: [Option<fn(&mut Registers)>; SvcSet::CAPACITY],
    pub calls_32: [Option<fn(&mut Registers)>; SvcSet::CAPACITY],
}

static CALLS: SetOnce<&'static CallTable> = SetOnce::new();

/// Sets the code for supervisor calls. The kernel does this before the first
/// process runs.
pub fn set_calls(calls: &'static CallTable) {
    CALLS.set(calls);
}

/// Why the process has stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Synchronous(ExceptionRegisters),
    Interrupt,
    SystemError(ExceptionRegisters),
}

/// The classes of exceptions, as in the upper bits of the syndrome.
#[doc(alias = "EsrEc")]
mod class {
    pub const UNKNOWN: u64 = 0x00;
    pub const CP15_MCR_MRC: u64 = 0x03;
    pub const CP15_MCRR_MRRC: u64 = 0x04;
    pub const CP14_MCR_MRC: u64 = 0x05;
    pub const FP_ACCESS: u64 = 0x07;
    pub const CP14_MRRC: u64 = 0x0C;
    pub const ILLEGAL_EXECUTION: u64 = 0x0E;
    pub const SVC_32: u64 = 0x11;
    pub const SVC_64: u64 = 0x15;
    pub const SYSTEM_INSTRUCTION_64: u64 = 0x18;
    pub const SVE_ZEN: u64 = 0x19;
    pub const INSTRUCTION_ABORT_EL0: u64 = 0x20;
    pub const PC_ALIGNMENT_FAULT: u64 = 0x22;
    pub const DATA_ABORT_EL0: u64 = 0x24;
    pub const SP_ALIGNMENT_FAULT: u64 = 0x26;
    pub const SERROR: u64 = 0x2F;
    pub const BREAK_POINT_EL0: u64 = 0x30;
    pub const SOFTWARE_STEP_EL0: u64 = 0x32;
    pub const WATCH_POINT_EL0: u64 = 0x34;
    pub const BKPT_INSTRUCTION: u64 = 0x38;
    pub const BRK_INSTRUCTION: u64 = 0x3C;
}

/// The status in the syndrome of an abort if the TLB has two entries for the
/// address.
const TLB_CONFLICT: u64 = 0x30;

const fn class_of(esr: u64) -> u64 {
    esr >> 26 & 0x3F
}

/// Runs `run` with interrupts, on the way into or out of the kernel.
fn with_interrupts<R>(run: impl FnOnce() -> R) -> R {
    // SAFETY: Only the exception has disabled them, and this module does not rely
    // on that where it calls this.
    unsafe { cpu::enable_interrupts() };
    let result = run();
    core::mem::forget(cpu::disable_interrupts());
    result
}

/// Handles what has stopped the process of the current thread, with interrupts
/// disabled. When this returns, the process continues with the registers in the
/// frame of the thread.
pub fn handle(cause: Cause) {
    let current = thread::current();
    let frame = UserFrame::current().expect("only processes run in user mode");
    match cause {
        Cause::Interrupt => handle_interrupt(current, &frame),
        Cause::SystemError(registers) => handle_exception(current, &frame, &registers),
        Cause::Synchronous(registers) => match class_of(registers.esr) {
            class::SVC_32 | class::SVC_64 => {
                if !handle_call(current, &frame, registers.esr as u8) {
                    handle_exception(current, &frame, &registers);
                }
            }
            class::FP_ACCESS => current.context().set_flag(ThreadFlags::FPU_RESTORE_NEEDED),
            class::INSTRUCTION_ABORT_EL0 | class::DATA_ABORT_EL0
                if registers.esr & 0x3F == TLB_CONFLICT =>
            {
                cpu::invalidate_tlb_of_page(ProcessAddress::new(registers.far));
            }
            _ => handle_exception(current, &frame, &registers),
        },
    }
    if current
        .context()
        .flags()
        .contains(ThreadFlags::FPU_RESTORE_NEEDED)
    {
        // SAFETY: This is the current thread. Interrupts stay disabled, and it
        // returns to the process now.
        unsafe { current.context().restore_fpu() };
    }
}

/// Does what a thread has to do before it continues in its process.
#[doc(alias = "HandleDpc")]
fn finish_work(current: &ThreadControl) {
    while !current.status().dpc().is_empty() {
        with_interrupts(|| {
            if current.status().is_termination_requested() {
                Thread::exit_current();
            }
            slab::destroy_closed();
        });
    }
}

/// Prepares the first step of a new thread into its process. Interrupts are
/// disabled.
pub(crate) fn enter_user_mode_first() {
    with_interrupts(debug::report_thread_start);
    let current = thread::current();
    finish_work(current);
    current
        .context()
        .clear_flag(ThreadFlags::IN_EXCEPTION_HANDLER);
}

/// Returns whether the thread has asked not to be interrupted.
#[doc(alias = "GetUserDisableCount")]
fn has_disabled_interrupts(current: &ThreadControl) -> bool {
    let region = current.user_region();
    region.is_some_and(|region| region.disable_count.load(Relaxed) != 0)
}

/// Keeps a thread on its core until it is done, if it has asked not to be
/// interrupted and no other one is ahead of it.
fn pin_if_needed(current: &ThreadControl) {
    if !has_disabled_interrupts(current) {
        return;
    }
    let process = current::process();
    let mut scheduler = sched::lock();
    if scheduler
        .pinned_thread(process.key(), cpu::current_core())
        .is_none()
    {
        process.pin_current_thread(&mut scheduler);
        if let Some(region) = current.user_region() {
            region.interrupt_flag.store(1, Relaxed);
        }
    }
}

#[doc(alias = "HandleInterrupt")]
fn handle_interrupt(current: &'static ThreadControl, frame: &UserFrame) {
    if interrupt::handle_next() {
        // The process could be in the middle of cache maintenance, which other
        // cores have to see before the thread can move there.
        let region = current.user_region();
        if region.is_some_and(|region| region.cache_maintenance_flag.load(Relaxed) != 0) {
            cpu::synchronize_data();
        }
        pin_if_needed(current);
        sched::schedule_after_interrupt();
    }
    if current.status().is_termination_requested() {
        with_interrupts(|| Thread::exit_current());
    }
    frame.set_step(true);
}

/// Runs a supervisor call. Returns false if the thread cannot make it.
#[doc(alias = "SvcHandler64")]
#[doc(alias = "SvcHandler32")]
fn handle_call(current: &ThreadControl, frame: &UserFrame, id: u8) -> bool {
    if !current.is_call_allowed(u32::from(id))
        || has_disabled_interrupts(current) && !current.status().is_pinned()
    {
        return false;
    }
    let is_64_bit = frame.is_64_bit();
    let calls = CALLS.get().expect("there are no supervisor calls yet");
    let calls = if is_64_bit {
        &calls.calls_64
    } else {
        &calls.calls_32
    };
    let Some(call) = calls[usize::from(id)] else {
        return false;
    };

    current.set_call(id);
    current.context().set_flag(ThreadFlags::CALLING_SVC);
    let mut registers = frame.arguments();
    if !is_64_bit {
        registers = registers.map(|value| value & u64::from(u32::MAX));
    }
    with_interrupts(|| call(&mut registers));
    if id == SvcId::ReturnFromException as u8 {
        // The process continues after an exception, see `return_from_exception`.
        frame.set_step(true);
        finish_work(current);
        current
            .context()
            .clear_flag(ThreadFlags::CALLING_SVC | ThreadFlags::IN_USER_EXCEPTION_HANDLER);
    } else {
        // A debugger can have changed the registers during the call.
        if !frame.is_completed() {
            frame.finish_call(&registers);
        }
        frame.set_step(false);
        finish_work(current);
        current.context().clear_flag(ThreadFlags::CALLING_SVC);
    }
    true
}

/// An exception as handlers and debuggers see it.
#[derive(Clone, Copy, Debug)]
struct Fault {
    esr: u64,
    far: u64,
    afsr0: u32,
    afsr1: u32,
    /// The instruction, for the exceptions that depend on it.
    instruction: u32,
}

impl Fault {
    fn class(&self) -> u64 {
        class_of(self.esr)
    }

    /// Hides the fault address if it is not valid, and does not tell what is
    /// mapped at an address that belongs to the kernel.
    fn without_secrets(mut self) -> Self {
        if matches!(
            self.class(),
            class::INSTRUCTION_ABORT_EL0 | class::DATA_ABORT_EL0
        ) {
            if self.esr & 0x43F == 0x410 {
                self.far = 0;
            } else if self.far >= MEMORY_REGION_39_SIZE {
                // A translation fault at level 0.
                self.esr = self.esr & 0xFFFF_FFC0 | 4;
            }
        }
        self
    }

    /// Returns the type for the handler of the process.
    fn exception_type(&self) -> ExceptionType {
        match self.class() {
            class::UNKNOWN
            | class::ILLEGAL_EXECUTION
            | class::CP15_MCR_MRC
            | class::CP15_MCRR_MRRC
            | class::CP14_MCR_MRC
            | class::CP14_MRRC
            | class::SYSTEM_INSTRUCTION_64
            | class::SVE_ZEN
            | class::BKPT_INSTRUCTION
            | class::BRK_INSTRUCTION
            | class::INSTRUCTION_ABORT_EL0 => ExceptionType::INSTRUCTION_ABORT,
            class::PC_ALIGNMENT_FAULT => ExceptionType::UNALIGNED_INSTRUCTION,
            class::SP_ALIGNMENT_FAULT => ExceptionType::UNALIGNED_DATA,
            class::SVC_32 | class::SVC_64 => ExceptionType::INVALID_SYSTEM_CALL,
            class::SERROR => ExceptionType::MEMORY_SYSTEM_ERROR,
            class::DATA_ABORT_EL0 if self.esr & 0x3F == 0x21 => ExceptionType::UNALIGNED_DATA,
            _ => ExceptionType::DATA_ABORT,
        }
    }

    /// Returns the event for a debugger.
    fn event(&self) -> Event {
        let break_point = |kind| SpecificException::BreakPoint { kind, address: 0 };
        let other = |kind| SpecificException::Other { kind, raw: 0 };
        let specific = match self.class() {
            class::UNKNOWN
            | class::ILLEGAL_EXECUTION
            | class::SVE_ZEN
            | class::BKPT_INSTRUCTION
            | class::BRK_INSTRUCTION => SpecificException::UndefinedInstruction {
                instruction: self.instruction,
            },
            class::PC_ALIGNMENT_FAULT | class::SP_ALIGNMENT_FAULT => {
                other(DebugException::ALIGNMENT_FAULT)
            }
            class::SVC_32 | class::SVC_64 => SpecificException::UndefinedSystemCall {
                id: self.esr as u32 & 0xFF,
            },
            class::BREAK_POINT_EL0 | class::SOFTWARE_STEP_EL0 => {
                break_point(BreakPointType::HARDWARE_INSTRUCTION)
            }
            class::WATCH_POINT_EL0 => break_point(BreakPointType::HARDWARE_DATA),
            class::SERROR => other(DebugException::MEMORY_SYSTEM_ERROR),
            class::INSTRUCTION_ABORT_EL0 => other(DebugException::INSTRUCTION_ABORT),
            _ => other(DebugException::DATA_ABORT),
        };
        let address = match self.class() {
            class::SERROR => 0,
            _ => self.far,
        };
        Event::of_current(DebugInfo::Exception { address, specific })
    }

    /// Tells a debugger about the exception, or stops the process until there is
    /// one. Returns whether the process continues.
    fn report(&self, process: &Process) -> bool {
        let event = self.event();
        let result = process.report_event(event);
        if result == Err(svc::STOP_PROCESSING_EXCEPTION) {
            return true;
        }
        let is_step = self.class() == class::SOFTWARE_STEP_EL0;
        if is_step && !process.is_attached_to_debugger() {
            return true;
        }
        if !is_step {
            log::print_exception("Exception occurred. ", process);
        }
        result != Err(svc::NOT_HANDLED) && process.enter_jit_debug(event)
    }
}

/// Handles an exception of the process. This does not return if the process ends.
#[doc(alias = "HandleException")]
fn handle_exception(
    current: &'static ThreadControl,
    frame: &UserFrame,
    registers: &ExceptionRegisters,
) {
    let mut context = frame.read();
    let mut fault = Fault {
        esr: registers.esr,
        far: registers.far,
        afsr0: registers.afsr0 as u32,
        afsr1: registers.afsr1 as u32,
        instruction: 0,
    };
    match fault.class() {
        class::UNKNOWN
        | class::ILLEGAL_EXECUTION
        | class::SVE_ZEN
        | class::BKPT_INSTRUCTION
        | class::BRK_INSTRUCTION => {
            fault.far = context.pc;
            fault.instruction = read_instruction(&context);
        }
        class::SVC_32 | class::SVC_64 => {
            // The process stays at the instruction that it cannot use, but loses the
            // same registers as in a call.
            context.pc -= context.call_size();
            if context.is_64_bit() {
                context.x[8..18].fill(0);
            }
            fault.far = context.pc;
            frame.write(&context);
        }
        class::BREAK_POINT_EL0 => fault.far = context.pc,
        _ => {}
    }

    let flags = current.context();
    flags.set_flag(ThreadFlags::IN_EXCEPTION_HANDLER);
    pin_if_needed(current);
    with_interrupts(|| {
        if current.status().is_termination_requested() {
            Thread::exit_current();
        }
        handle_user_exception(frame, context, fault);
    });
    finish_work(current);
    flags.clear_flag(ThreadFlags::IN_EXCEPTION_HANDLER);
}

/// Reads the instruction at which the process has stopped, or zero if it is not
/// accessible.
#[doc(alias = "GetInstructionDataUserMode")]
fn read_instruction(context: &ExceptionContext) -> u32 {
    let at = |address| ProcessAddress::new(address);
    if context.is_thumb() {
        let pc = context.pc & !1;
        let Ok(first) = user::read::<u16>(at(pc)) else {
            return 0;
        };
        if first >> 11 & 0b11110 != 0b11110 {
            return u32::from(first);
        }
        return user::read::<u16>(at(pc + 2))
            .map_or(0, |second| u32::from(first) << 16 | u32::from(second));
    }
    user::read::<u32>(at(context.pc))
        .or_else(|error| {
            let is_allowed = kernel::settings().contains(Settings::DEBUG_MODE);
            if is_allowed && context.pc.is_multiple_of(4) {
                user::read_instruction(at(context.pc))
            } else {
                Err(error)
            }
        })
        .unwrap_or(0)
}

#[doc(alias = "HandleUserException")]
fn handle_user_exception(frame: &UserFrame, mut context: ExceptionContext, raw: Fault) {
    let process = current::process();
    let fault = raw.without_secrets();
    frame.set_step(true);
    context.psr |= ExceptionContext::PSR_STEP;

    let is_break_instruction = matches!(
        fault.class(),
        class::UNKNOWN
            | class::ILLEGAL_EXECUTION
            | class::BKPT_INSTRUCTION
            | class::BRK_INSTRUCTION
    ) && process.is_attached_to_debugger()
        && debug::is_break_instruction(fault.instruction, &context);
    let is_break_point = matches!(
        fault.class(),
        class::BREAK_POINT_EL0 | class::SOFTWARE_STEP_EL0 | class::WATCH_POINT_EL0
    );
    if kernel::settings().contains(Settings::USER_EXCEPTION_HANDLERS)
        && !is_break_instruction
        && !is_break_point
        && process.enter_user_exception()
    {
        current::thread().save_fault(raw.esr, raw.far, raw.instruction);
        let (address, region) = process.local_region();
        let entry = process.program().code_address;
        frame.write(&enter_handler(&context, &fault, entry, address, region));
        let current = thread::current();
        let calls = permissions::in_exception(process.allowed_calls(), &current.allowed_calls());
        current.set_allowed_calls(calls);
        current
            .context()
            .set_flag(ThreadFlags::IN_USER_EXCEPTION_HANDLER);
        return;
    }

    stop_stepping(thread::current(), &fault);
    if fault.report(&process) {
        return;
    }
    drop(process);
    Process::exit_current(-1);
}

/// Lets the process run again until its debugger wants another step.
fn stop_stepping(current: &ThreadControl, fault: &Fault) {
    const STEP: ThreadFlags = ThreadFlags::HARDWARE_SINGLE_STEP;
    let context = current.context();
    // Without the flag, the debugger is gone but the core still makes steps.
    if context.flags().contains(STEP) || fault.class() == class::SOFTWARE_STEP_EL0 {
        context.clear_flag(STEP);
        steps::set_single_step(false);
    }
}

/// Stores the exception in the memory of the process, and returns the registers
/// with which its handler starts.
fn enter_handler(
    context: &ExceptionContext,
    fault: &Fault,
    entry: ProcessAddress,
    address: ProcessAddress,
    region: &ThreadLocalRegion,
) -> ExceptionContext {
    let mut handler = context.clone();
    handler.pc = entry.get();
    handler.x[0] = u64::from(fault.exception_type().0);
    // The handler has the memory in front of the values as its stack.
    let info = if context.is_64_bit() {
        let info = aarch64::ExceptionInfo {
            r: core::array::from_fn(|index| context.x[index]),
            lr: context.x[30],
            sp: context.sp,
            pc: context.pc,
            pstate: context.psr & ExceptionContext::PSR_MASK_64,
            afsr0: fault.afsr0,
            afsr1: fault.afsr1,
            esr: fault.esr as u32,
            far: fault.far,
        };
        let offset = offset_of!(aarch64::ProcessLocalRegion, exception_info);
        store(region, offset, bytemuck::cast_ref::<_, [u32; 30]>(&info));
        handler.sp = (address.get() + offset as u64) & !0xF;
        handler.psr = 0;
        offset
    } else {
        let status = aarch32::ExceptionInfoStatus64 {
            pstate: context.psr & ExceptionContext::PSR_MASK_32,
            afsr0: fault.afsr0,
            afsr1: fault.afsr1,
            esr: fault.esr as u32,
            far: fault.far as u32,
        };
        let info = aarch32::ExceptionInfo {
            r: core::array::from_fn(|index| context.x[index] as u32),
            sp: context.x[13] as u32,
            lr: context.x[14] as u32,
            pc: context.pc as u32,
            flags: 1,
            status: status.into(),
        };
        let offset = offset_of!(aarch32::ProcessLocalRegion, exception_info);
        store(region, offset, bytemuck::cast_ref::<_, [u32; 18]>(&info));
        handler.x[13] = (address.get() + offset as u64) & !7;
        handler.psr = ExceptionContext::PSR_AARCH32;
        offset
    };
    handler.x[1] = address.get() + info as u64;
    handler
}

/// Returns the registers that the handler of the process has left behind.
fn leave_handler(context: &ExceptionContext, region: &ThreadLocalRegion) -> ExceptionContext {
    let mut next = context.clone();
    let mask = if context.is_64_bit() {
        let mut words = [0; 30];
        let offset = offset_of!(aarch64::ProcessLocalRegion, exception_info);
        load(region, offset, &mut words);
        let info: aarch64::ExceptionInfo = bytemuck::cast(words);
        next.x[..9].copy_from_slice(&info.r);
        next.x[30] = info.lr;
        next.sp = info.sp;
        next.pc = info.pc;
        next.psr = info.pstate;
        ExceptionContext::PSR_MASK_64
    } else {
        let mut words = [0; 18];
        let offset = offset_of!(aarch32::ProcessLocalRegion, exception_info);
        load(region, offset, &mut words);
        let info: aarch32::ExceptionInfo = bytemuck::cast(words);
        for (to, from) in next.x.iter_mut().zip(info.r) {
            *to = u64::from(from);
        }
        next.x[13] = u64::from(info.sp);
        next.x[14] = u64::from(info.lr);
        next.pc = u64::from(info.pc);
        next.psr = info.status_64().pstate;
        ExceptionContext::PSR_MASK_32
    };
    // The process cannot give itself more rights.
    next.psr = next.psr & mask | context.psr & !mask;
    next.write = 1;
    next
}

/// Returns the words of a region from `offset`, which is behind the part that the
/// kernel uses for threads.
fn words(region: &ThreadLocalRegion, offset: usize) -> impl Iterator<Item = &AtomicU32> {
    let first = (offset - offset_of!(ThreadLocalRegion, user)) / size_of::<u32>();
    region.user[first..].iter()
}

fn store(region: &ThreadLocalRegion, offset: usize, values: &[u32]) {
    for (word, &value) in words(region, offset).zip(values) {
        word.store(value, Relaxed);
    }
}

fn load(region: &ThreadLocalRegion, offset: usize, values: &mut [u32]) {
    for (value, word) in values.iter_mut().zip(words(region, offset)) {
        *value = word.load(Relaxed);
    }
}

/// Lets the process continue where the exception happened that it has handled.
/// With an error it was not handled, and a debugger or the end of the process is
/// next.
///
/// The supervisor call for this has no result, so its registers are ignored.
#[doc(alias = "ReturnFromException")]
pub fn return_from_exception(result: Result) {
    let process = current::process();
    let current = thread::current();
    let frame = UserFrame::current().expect("only processes handle exceptions");
    let next = leave_handler(&frame.read(), process.local_region().1);
    if process.leave_user_exception() {
        let calls =
            permissions::after_exception(&current.allowed_calls(), current.status().is_pinned());
        current.set_allowed_calls(calls);
        frame.write(&next);
        if result.is_ok() {
            return;
        }
        let (esr, far, instruction) = current::thread().saved_fault();
        let fault = Fault {
            esr,
            far,
            afsr0: 0,
            afsr1: 0,
            instruction,
        };
        if fault.without_secrets().report(&process) {
            return;
        }
    }
    drop(process);
    Process::exit_current(-1);
}
