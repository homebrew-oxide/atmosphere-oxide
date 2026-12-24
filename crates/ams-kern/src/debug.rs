// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Debuggers of processes.
//!
//! A process with a debugger stops for each event. All its threads are suspended
//! then until the debugger lets them continue.

use core::sync::atomic::Ordering::Relaxed;

use ams_kern_arch::exception::{ExceptionContext, ThreadFlags};
use ams_kern_arch::{cpu, debug as registers, timer};
use ams_kern_base::cell::SchedulerCell;
use ams_kern_base::sched::{self, SchedulerGuard};
use ams_kern_base::slab::{KRef, Kind, Object, Slab};
use ams_kern_base::thread::{self, ThreadControl, UserFrame};
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::arena::Slot;
use ams_kern_core::capabilities::DebugPermission;
use ams_kern_core::memory::{Info, State};
use ams_kern_core::queue::{Node, QueuePool};
use ams_kern_core::scheduler::{RunState, Suspension, SyncKey, Timeout};
use ams_results::{Result, svc};
use ams_svc::aarch64::ThreadContext;
use ams_svc::lp64::LastThreadContext;
use ams_svc::{
    BreakReason, ContinueFlag, DebugEventFlag, DebugInfo, Handle, HardwareBreakPointRegisterName,
    MemoryState, SpecificException, SvcId, ThreadContextFlag, ThreadExitReason,
};

use crate::process::Process;
use crate::thread::{Thread, sleep};
use crate::{current, log};

/// Something that a debugger gets to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "KEventInfo")]
pub struct Event {
    pub flags: DebugEventFlag,
    /// Zero for the process.
    pub thread_id: u64,
    pub info: DebugInfo,
}

/// The memory for the events of all processes.
pub type EventSlot = Slot<Node<Event>>;

pub(crate) static EVENTS: SchedulerCell<Option<QueuePool<Event>>> = SchedulerCell::new(None);

/// Provides the memory for events. Debuggers miss all events that do not fit.
pub fn initialize(memory: &'static mut [EventSlot]) {
    let mut guard = sched::lock();
    *EVENTS.borrow_mut(guard.split().1) = Some(QueuePool::new(memory));
}

impl Event {
    pub(crate) const fn new(thread_id: u64, info: DebugInfo) -> Self {
        Self {
            flags: DebugEventFlag::STOPPED,
            thread_id,
            info,
        }
    }

    /// Returns an event of the current thread.
    pub(crate) fn of_current(info: DebugInfo) -> Self {
        Self::new(thread::current().id(), info)
    }

    pub(crate) fn for_new_thread(thread: &ThreadControl) -> Self {
        let info = DebugInfo::CreateThread {
            thread_id: thread.id(),
            tls_address: thread.user_region_address().get(),
        };
        Self::new(thread.id(), info)
    }

    pub(crate) fn hide_instruction(&mut self) {
        if let DebugInfo::Exception { specific, .. } = &mut self.info
            && let SpecificException::UndefinedInstruction { instruction } = specific
        {
            *instruction = 0;
        }
    }
}

/// Tells the debugger of the current process about an event, and waits until it
/// lets the thread continue. Without a debugger this is a success.
///
/// For an exception, [`svc::STOP_PROCESSING_EXCEPTION`] means that the debugger has
/// handled it, and [`svc::NOT_HANDLED`] that it does not want to know.
#[doc(alias = "OnDebugEvent")]
pub fn report(info: DebugInfo) -> Result {
    current::process().report_event(Event::of_current(info))
}

/// Tells the debugger about the current thread, which has just started.
pub(crate) fn report_thread_start() {
    let current = thread::current();
    if !current.debugger.is_attached.load(Relaxed) {
        let _ = current::process().report_event(Event::for_new_thread(current));
    }
}

/// Tells the debugger that the current thread ends.
#[doc(alias = "OnExitThread")]
pub(crate) fn report_thread_exit(process: &Process) {
    let reason = if thread::current().status().is_termination_requested() {
        ThreadExitReason::TERMINATE_THREAD
    } else {
        ThreadExitReason::EXIT_THREAD
    };
    let _ = process.report_event(Event::of_current(DebugInfo::ExitThread { reason }));
}

/// Stops the current process because it asked for that. If nobody debugs it and
/// the reason is not only a notification, it ends.
#[doc(alias = "Break")]
#[doc(alias = "BreakIfAttached")]
pub fn user_break(reason: BreakReason, address: u64, size: u64) {
    let process = current::process();
    let frame = UserFrame::current().expect("only processes stop themselves");
    // A debugger can have moved the thread when the next one gets the event.
    let event = || {
        Event::of_current(DebugInfo::Exception {
            address: frame.read().pc,
            specific: SpecificException::UserBreak {
                reason,
                address,
                size,
            },
        })
    };
    let is_notification = reason.0 & BreakReason::NOTIFICATION_ONLY_FLAG.0 != 0;
    let mut is_handled = process.is_attached_to_debugger() && process.report_event(event()).is_ok();
    if !is_handled && !is_notification {
        log::print_exception("Break() called. ", &process);
        is_handled = process.enter_jit_debug(event());
        if !is_handled {
            drop(process);
            Process::exit_current(-1);
        }
    }
    if is_handled {
        // The debugger decides where the process continues.
        frame.repeat_call();
    }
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

/// A debugger of a process, until its end.
#[derive(Debug)]
#[doc(alias = "KDebug")]
#[doc(alias = "KDebugBase")]
pub struct Debug {
    key: Option<SyncKey>,
    process: Option<KRef<Process>>,
}

impl Object for Debug {
    const KIND: Kind = Kind::Debug;
    const EMPTY: Self = Self {
        key: None,
        process: None,
    };
    type Leftover = Option<KRef<Process>>;

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<Debug> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) -> Self::Leftover {
        if let Some(process) = &self.process {
            process.detach_debugger();
        }
        if let Some(key) = self.key.take() {
            sched::lock().remove_object(key);
        }
        self.process.take()
    }
}

impl Debug {
    /// Stops a process and becomes its debugger.
    pub fn attach(target: &KRef<Process>) -> Result<KRef<Self>> {
        let permission = current::process().capabilities().debug();
        let mut debug = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        let key = sched::lock().create_object().ok_or(svc::OUT_OF_RESOURCE)?;
        debug.key = Some(key);
        target.attach_debugger(key, permission == DebugPermission::ForceProduction)?;
        debug.process = Some(target.clone());
        Ok(debug.share())
    }

    /// Returns the name for waiting. The object is signaled while there are events,
    /// and after the end of the process.
    pub fn key(&self) -> SyncKey {
        self.key.expect("the debugger is not set up")
    }

    #[doc(alias = "GetProcessUnsafe")]
    pub fn process(&self) -> &KRef<Process> {
        self.process.as_ref().expect("the debugger is not set up")
    }

    #[doc(alias = "BreakProcess")]
    pub fn stop_process(&self) -> Result {
        self.process().stop_for_debugger()
    }

    pub fn terminate_process(&self) {
        // Upstream also ignores that the process can already have ended.
        let _ = self.process().terminate(-1);
    }

    #[doc(alias = "GetDebugEventInfo")]
    pub fn next_event(&self) -> Result<Event> {
        self.process().next_event()
    }

    /// Lets threads continue. They are the ones in `thread_ids`, or all others,
    /// depending on the flags.
    #[doc(alias = "ContinueDebug")]
    pub fn continue_process(&self, flags: ContinueFlag, thread_ids: &[u64]) -> Result {
        self.process().continue_from_debugger(flags, thread_ids)
    }

    /// Waits until a suspended thread has stopped. It cannot continue as long as
    /// the guard exists.
    fn stopped_thread(&self, id: u64) -> Result<(&'static ThreadControl, SchedulerGuard)> {
        /// Ten microseconds, in which the thread can leave the kernel.
        const PAUSE: i64 = 192;

        let thread = Thread::from_id(id).ok_or(svc::INVALID_ID)?;
        if !thread
            .process()
            .is_some_and(|process| process.is(self.process()))
        {
            return Err(svc::INVALID_ID);
        }
        let key = thread.key();
        if sched::lock().state(key) == RunState::Terminated {
            return Err(svc::TERMINATION_REQUESTED);
        }
        // Upstream notes that official kernels wait forever here.
        if key == thread::current().key() {
            return Err(svc::INVALID_ID);
        }
        loop {
            {
                let guard = sched::lock();
                if !guard.is_suspend_requested(key, Suspension::DEBUG) {
                    return Err(svc::INVALID_STATE);
                }
                if guard.is_stopped(key) {
                    return Ok((thread.control(), guard));
                }
            }
            if thread::current().status().is_termination_requested() {
                return Err(svc::TERMINATION_REQUESTED);
            }
            sleep(Timeout::At(timer::tick() + PAUSE));
        }
    }

    /// Fills `out` with registers of a stopped thread.
    #[doc(alias = "GetThreadContext")]
    pub fn thread_context(
        &self,
        id: u64,
        parts: ThreadContextFlag,
        out: &mut ThreadContext,
    ) -> Result {
        let (thread, _guard) = self.stopped_thread(id)?;
        // SAFETY: The thread belongs to a process and does not run while the
        // scheduler is locked.
        unsafe { thread.debug_context(parts, out) };
        Ok(())
    }

    #[doc(alias = "SetThreadContext")]
    pub fn set_thread_context(
        &self,
        id: u64,
        context: &ThreadContext,
        parts: ThreadContextFlag,
    ) -> Result {
        let (thread, _guard) = self.stopped_thread(id)?;
        let step = ThreadFlags::HARDWARE_SINGLE_STEP;
        let step_parts = ThreadContextFlag::SET_SINGLE_STEP | ThreadContextFlag::CLEAR_SINGLE_STEP;
        if parts.contains(ThreadContextFlag::SET_SINGLE_STEP) {
            thread.context().set_flag(step);
        } else if parts.contains(ThreadContextFlag::CLEAR_SINGLE_STEP) {
            thread.context().clear_flag(step);
        }
        if parts.intersects(step_parts) && (parts - step_parts).is_empty() {
            return Ok(());
        }
        // Only after these calls, a debugger can choose where the thread continues.
        const CALLS: [u8; 2] = [SvcId::Break as u8, SvcId::ReturnFromException as u8];
        if thread.current_call().is_some_and(|id| !CALLS.contains(&id)) {
            return Err(svc::INVALID_STATE);
        }
        // SAFETY: As above.
        unsafe { thread.set_debug_context(context, parts) };
        Ok(())
    }

    /// Returns the registers and the identifier of the thread that the current one
    /// has interrupted on this core, if it belongs to the process.
    #[doc(alias = "GetRunningThreadInfo")]
    pub fn interrupted_thread(&self) -> Result<(LastThreadContext, u64)> {
        let guard = sched::lock();
        let key = guard.interrupted_thread(self.process().key(), cpu::current_core())?;
        let thread = thread::at(key.index());
        // SAFETY: The thread belongs to the process. It does not run while the
        // scheduler is locked.
        Ok((unsafe { thread.last_context() }, thread.id()))
    }

    /// Returns the memory block of the process at an address.
    #[doc(alias = "QueryMemoryInfo")]
    pub fn query_memory(&self, address: ProcessAddress) -> Result<Info> {
        self.process().has_production_debugger()?;
        self.process().page_table().query(address)
    }

    /// Copies memory of the process to the current one.
    pub fn read_memory(&self, to: ProcessAddress, from: ProcessAddress, size: usize) -> Result {
        let is_production = self.process().has_production_debugger()?;
        let current = current::process();
        let (current, target) = (current.page_table(), self.process().page_table());
        self.for_each_block(to, from, size, |offset, size, state| {
            let (to, from) = (to + offset, from + offset);
            if state.user_state() != MemoryState::IO {
                target.read_for_debugger(to, from, size, is_production)
            } else if is_production {
                Err(svc::INVALID_CURRENT_MEMORY)
            } else {
                target.read_io_for_debugger(current, to, from, size, state)
            }
        })
    }

    /// Copies memory of the current process to the one with the debugger.
    pub fn write_memory(&self, to: ProcessAddress, from: ProcessAddress, size: usize) -> Result {
        self.process().has_production_debugger()?;
        let current = current::process();
        let (current, target) = (current.page_table(), self.process().page_table());
        self.for_each_block(from, to, size, |offset, size, state| {
            let (to, from) = (to + offset, from + offset);
            if state.user_state() == MemoryState::IO {
                target.write_io_for_debugger(current, to, from, size, state)
            } else {
                target.write_for_debugger(to, from, size)
            }
        })
    }

    /// Calls `copy` with the offset, the size and the state of each memory block in
    /// a range of the process. `buffer` is where the current process has the data.
    fn for_each_block(
        &self,
        buffer: ProcessAddress,
        address: ProcessAddress,
        size: usize,
        mut copy: impl FnMut(usize, usize, State) -> Result,
    ) -> Result {
        let table = self.process().page_table();
        let current = current::process();
        if !table.contains(address, size)
            || !current.page_table().is_safe_user_pointer(buffer, size)
        {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        let mut offset = 0;
        while offset < size {
            let next = address + offset;
            let block = table.query(next)?;
            if block.state == State::INACCESSIBLE {
                return Err(svc::INVALID_ADDRESS);
            }
            let part = (size - offset).min(block.end_address() - next);
            copy(offset, part, block.state)?;
            offset += part;
        }
        Ok(())
    }
}

/// Sets a break point or a watch point of the current core for all processes, or
/// removes it. The value of a break point that only stops one process is a handle
/// for its debugger.
pub fn set_hardware_break_point(
    name: HardwareBreakPointRegisterName,
    flags: u64,
    value: u64,
) -> Result {
    let last = registers::last_registers();
    let index = name.0 & 0xF;
    if name <= HardwareBreakPointRegisterName::I15 {
        let (flags, is_context) = break_point_flags(index, flags, &last)?;
        let value = match (flags, is_context) {
            (0, _) => 0,
            (_, false) => value,
            (_, true) => {
                let handle = Handle(value as u32);
                let debug = current::process().get::<KRef<Debug>>(handle)?;
                debug.process().id() & u64::from(u32::MAX)
            }
        };
        registers::set_break_point(index, flags, value);
    } else if name <= HardwareBreakPointRegisterName::D15 {
        let flags = watch_point_flags(index, flags, &last)?;
        registers::set_watch_point(index, flags, if flags == 0 { 0 } else { value });
    } else {
        return Err(svc::INVALID_ENUM_VALUE);
    }
    Ok(())
}

const ENABLED: u64 = 1 << 0;
/// The process and not the kernel is stopped.
const USER_MODE: u64 = 2 << 1;
const NOT_SECURE: u64 = 1 << 14;
/// The bits that decide where the processor stops, which the kernel sets itself.
const RIGHTS: u64 = 3 << 14 | 1 << 13 | 3 << 1;
/// A break or watch point that depends on another break point.
const LINKED: u64 = 1 << 20;
const COMPARES_PROCESS: u64 = 1 << 21;

/// Checks the control value of a break point and completes it. Also returns
/// whether it compares the process.
fn break_point_flags(
    index: u32,
    flags: u64,
    last: &registers::LastRegisters,
) -> Result<(u64, bool)> {
    const STOPS_ELSEWHERE: u64 = 1 << 22;
    const FORBIDDEN: u64 = !0 << 23 | 0xF << 9 | 3 << 3 | RIGHTS;

    if index > last.break_point {
        return Err(svc::NOT_SUPPORTED);
    }
    if flags & ENABLED == 0 {
        return Ok((0, false));
    }
    if flags & FORBIDDEN != 0 || flags & (COMPARES_PROCESS | LINKED) == 0 {
        return Err(svc::INVALID_COMBINATION);
    }
    let is_context = flags & COMPARES_PROCESS != 0;
    if is_context {
        if index < last.break_point - last.context_aware {
            return Err(svc::NOT_SUPPORTED);
        }
        if flags & STOPS_ELSEWHERE != 0 {
            return Err(svc::INVALID_COMBINATION);
        }
    }
    Ok((flags | NOT_SECURE | USER_MODE, is_context))
}

/// Checks the control value of a watch point and completes it.
fn watch_point_flags(index: u32, flags: u64, last: &registers::LastRegisters) -> Result<u64> {
    const FORBIDDEN: u64 = !0 << 32 | 0xF << 20 | RIGHTS;

    if index > last.watch_point {
        return Err(svc::NOT_SUPPORTED);
    }
    if flags & ENABLED == 0 {
        return Ok(0);
    }
    if flags & FORBIDDEN != 0 {
        return Err(svc::INVALID_COMBINATION);
    }
    Ok(flags | LINKED | NOT_SECURE | USER_MODE)
}
