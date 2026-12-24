// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Other processes, for tests of debuggers.
//!
//! They are data: threads with registers, and memory with bytes. A [`Program`] decides what happens
//! when the threads run.

use core::fmt;
use core::ops::Range;
use std::boxed::Box;
use std::collections::{BTreeMap, VecDeque};
use std::vec::Vec;

use ams_results::{Result, svc};
use ams_svc::aarch64::ThreadContext;
use ams_svc::lp64::DebugEventInfo;
use ams_svc::{
    ContinueFlag, CreateProcessParameterFlag, DebugEventFlag, DebugException, DebugInfo,
    DebugThreadParam, Handle, HardwareBreakPointRegisterName, InfoType, MemoryAttribute,
    MemoryInfo, MemoryPermission, MemoryState, ProcessExitReason, SpecificException,
    ThreadContextFlag, ThreadExitReason, ThreadState, ThreadSuspend,
};

use super::kernel::{Kernel, Object};
use super::memory::PAGE_SIZE;

/// The number of cores that have breakpoint registers.
pub const CORE_COUNT: usize = 4;

/// The code of an [`OtherProcess`].
pub trait Program: Send {
    /// Runs the threads that are not suspended, until one of them reports something to the debugger
    /// or the program has nothing to do. The kernel calls this when a debugger continues threads.
    fn run(&mut self, process: &mut OtherProcess, registers: &DebugRegisters);
}

/// A thread of another process.
#[derive(Clone, Debug)]
pub struct OtherThread {
    pub id: u64,
    pub thread_local_region: u64,
    pub context: ThreadContext,
    pub priority: u32,
    pub core: u32,
    pub state: ThreadState,
    /// Whether a debugger wants an event after the next instruction.
    pub is_single_step: bool,
    is_suspended: bool,
}

impl OtherThread {
    pub fn new(id: u64, thread_local_region: u64, context: ThreadContext) -> Self {
        Self {
            id,
            thread_local_region,
            context,
            priority: 44,
            core: 0,
            state: ThreadState::RUNNING,
            is_single_step: false,
            is_suspended: false,
        }
    }

    /// Returns whether a debugger stopped the thread.
    pub fn is_suspended(&self) -> bool {
        self.is_suspended
    }

    fn is_active(&self) -> bool {
        self.state == ThreadState::RUNNING && !self.is_suspended
    }
}

/// Mapped memory of another process.
#[derive(Clone, Debug)]
pub struct OtherMemory {
    pub address: u64,
    pub state: MemoryState,
    pub permission: MemoryPermission,
    pub attribute: MemoryAttribute,
    pub data: Vec<u8>,
}

impl OtherMemory {
    /// The data grows to whole pages.
    pub fn new(
        address: u64,
        state: MemoryState,
        permission: MemoryPermission,
        mut data: Vec<u8>,
    ) -> Self {
        data.resize(data.len().next_multiple_of(PAGE_SIZE), 0);
        Self {
            address,
            state,
            permission,
            attribute: MemoryAttribute::empty(),
            data,
        }
    }

    fn range(&self) -> Range<u64> {
        self.address..self.address + self.data.len() as u64
    }

    /// The kernel lets debuggers access code whatever its permission is.
    fn is_code(&self) -> bool {
        matches!(
            self.state,
            MemoryState::CODE
                | MemoryState::CODE_DATA
                | MemoryState::ALIAS_CODE
                | MemoryState::ALIAS_CODE_DATA
        )
    }
}

#[derive(Debug, Default)]
struct Debugger {
    events: VecDeque<DebugEventInfo>,
    flags: ContinueFlag,
    core: u32,
}

impl Debugger {
    fn push(&mut self, thread_id: u64, info: DebugInfo) {
        let flags = match info {
            DebugInfo::ExitProcess { .. } => DebugEventFlag::empty(),
            _ => DebugEventFlag::STOPPED,
        };
        let event = DebugEventInfo::new(flags.bits(), thread_id, info);
        self.events.push_back(event);
    }
}

/// A process that is not the one of the test.
pub struct OtherProcess {
    pub id: u64,
    pub program_id: u64,
    pub name: [u8; 12],
    pub flags: CreateProcessParameterFlag,
    pub user_exception_context_address: u64,
    /// What `GetInfo` returns.
    pub info: BTreeMap<InfoType, u64>,
    pub threads: Vec<OtherThread>,
    /// The mappings, which do not overlap.
    pub memory: Vec<OtherMemory>,
    /// The ID of the thread that crashed the process, and its exception. The process waits for a
    /// debugger then.
    pub crash: Option<(u64, DebugInfo)>,
    program: Option<Box<dyn Program>>,
    debugger: Option<Debugger>,
    is_terminated: bool,
}

impl fmt::Debug for OtherProcess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OtherProcess")
            .field("id", &self.id)
            .field("program_id", &self.program_id)
            .field("threads", &self.threads)
            .field("debugger", &self.debugger)
            .field("is_terminated", &self.is_terminated)
            .finish_non_exhaustive()
    }
}

impl OtherProcess {
    /// Creates a process with a 39-bit address space that has no threads and no memory yet.
    pub fn new(id: u64, program_id: u64, name: &str) -> Self {
        let mut bytes = [0; 12];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Self {
            id,
            program_id,
            name: bytes,
            flags: CreateProcessParameterFlag::IS_64_BIT
                | CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39,
            user_exception_context_address: 0,
            info: BTreeMap::new(),
            threads: Vec::new(),
            memory: Vec::new(),
            crash: None,
            program: None,
            debugger: None,
            is_terminated: false,
        }
    }

    /// Sets what the threads do.
    #[must_use]
    pub fn with_program(mut self, program: impl Program + 'static) -> Self {
        self.program = Some(Box::new(program));
        self
    }

    pub fn is_debugged(&self) -> bool {
        self.debugger.is_some()
    }

    pub fn is_terminated(&self) -> bool {
        self.is_terminated
    }

    /// Returns the flags of the last continue.
    pub fn continue_flags(&self) -> Option<ContinueFlag> {
        self.debugger.as_ref().map(|debugger| debugger.flags)
    }

    /// Returns the core of the thread that called the last continue.
    pub fn continue_core(&self) -> Option<u32> {
        self.debugger.as_ref().map(|debugger| debugger.core)
    }

    pub fn thread(&mut self, id: u64) -> Option<&mut OtherThread> {
        self.threads.iter_mut().find(|thread| thread.id == id)
    }

    /// Returns the bytes from an address to the end of its mapping.
    pub fn bytes(&mut self, address: u64) -> Option<&mut [u8]> {
        let is_there = |memory: &&mut OtherMemory| memory.range().contains(&address);
        let memory = self.memory.iter_mut().find(is_there)?;
        let offset = (address - memory.address) as usize;
        Some(&mut memory.data[offset..])
    }

    fn suspend(&mut self) {
        for thread in &mut self.threads {
            thread.is_suspended = true;
        }
    }

    /// Reports an exception of a thread, which stops the process. Returns whether there is a
    /// debugger that wants to know about it.
    pub fn raise(&mut self, thread_id: u64, address: u64, specific: SpecificException) -> bool {
        let Some(debugger) = &mut self.debugger else {
            return false;
        };
        if !debugger
            .flags
            .contains(ContinueFlag::ENABLE_EXCEPTION_EVENT)
        {
            return false;
        }
        debugger.push(thread_id, DebugInfo::Exception { address, specific });
        self.suspend();
        true
    }

    /// Adds a thread, and reports it to a debugger.
    pub fn start_thread(&mut self, thread: OtherThread) {
        let info = DebugInfo::CreateThread {
            thread_id: thread.id,
            tls_address: thread.thread_local_region,
        };
        let id = thread.id;
        self.threads.push(thread);
        if let Some(debugger) = &mut self.debugger {
            debugger.push(id, info);
            self.suspend();
        }
    }

    /// Ends a thread, and reports that to a debugger.
    pub fn end_thread(&mut self, id: u64, reason: ThreadExitReason) {
        self.threads.retain(|thread| thread.id != id);
        if let Some(debugger) = &mut self.debugger {
            debugger.push(id, DebugInfo::ExitThread { reason });
            self.suspend();
        }
    }

    /// Ends the process, and reports that to a debugger.
    pub fn exit(&mut self, reason: ProcessExitReason) {
        if self.is_terminated {
            return;
        }
        self.is_terminated = true;
        self.threads.clear();
        if let Some(debugger) = &mut self.debugger {
            debugger.push(0, DebugInfo::ExitProcess { reason });
        }
    }

    fn attach(&mut self) -> Result {
        if self.is_debugged() {
            return Err(svc::BUSY);
        }
        if self.is_terminated {
            return Err(svc::PROCESS_TERMINATED);
        }
        let mut debugger = Debugger::default();
        let created = DebugInfo::CreateProcess {
            program_id: self.program_id,
            process_id: self.id,
            name: self.name,
            flags: self.flags.bits(),
            user_exception_context_address: self.user_exception_context_address,
        };
        debugger.push(0, created);
        for thread in &self.threads {
            if matches!(thread.state, ThreadState::RUNNING | ThreadState::WAITING) {
                let created = DebugInfo::CreateThread {
                    thread_id: thread.id,
                    tls_address: thread.thread_local_region,
                };
                debugger.push(thread.id, created);
            }
        }
        if let Some((thread_id, exception)) = self.crash {
            debugger.push(thread_id, exception);
        }
        let attached = DebugInfo::Exception {
            address: 0,
            specific: SpecificException::Other {
                kind: DebugException::DEBUGGER_ATTACHED,
                raw: 0,
            },
        };
        debugger.push(0, attached);
        self.debugger = Some(debugger);
        self.suspend();
        Ok(())
    }

    fn detach(&mut self) {
        self.debugger = None;
        for thread in &mut self.threads {
            thread.is_single_step = false;
            thread.is_suspended = self.crash.is_some();
        }
    }

    /// Returns the debugger if the process still runs.
    fn debugger(&mut self) -> Result<&mut Debugger> {
        match (&mut self.debugger, self.is_terminated) {
            (Some(debugger), false) => Ok(debugger),
            _ => Err(svc::PROCESS_TERMINATED),
        }
    }

    fn break_in(&mut self) -> Result {
        const NO_THREAD: u64 = u64::MAX;
        let active_thread_ids = core::array::from_fn(|core| {
            let is_on_core =
                |thread: &&OtherThread| thread.is_active() && thread.core as usize == core;
            let thread = self.threads.iter().find(is_on_core);
            thread.map_or(NO_THREAD, |thread| thread.id)
        });
        let specific = SpecificException::DebuggerBreak { active_thread_ids };
        let exception = DebugInfo::Exception {
            address: 0,
            specific,
        };
        self.debugger()?.push(0, exception);
        self.suspend();
        Ok(())
    }

    fn resume(&mut self, flags: ContinueFlag, thread_ids: &[u64], core: u32) -> Result {
        let debugger = self.debugger()?;
        if !debugger.events.is_empty() {
            return Err(svc::BUSY);
        }
        debugger.flags = flags;
        debugger.core = core;
        self.crash = None;
        for thread in &mut self.threads {
            let is_listed = thread_ids.contains(&thread.id);
            let should_continue = flags.contains(ContinueFlag::CONTINUE_ALL)
                || is_listed != flags.contains(ContinueFlag::CONTINUE_OTHERS);
            thread.is_suspended &= !should_continue;
        }
        Ok(())
    }

    fn run(&mut self, registers: &DebugRegisters) {
        if !self.threads.iter().any(OtherThread::is_active) {
            return;
        }
        if let Some(mut program) = self.program.take() {
            program.run(self, registers);
            self.program = Some(program);
        }
    }

    fn stopped_thread(&mut self, id: u64) -> Result<&mut OtherThread> {
        self.debugger()?;
        match self.thread(id).ok_or(svc::INVALID_ID)? {
            thread if thread.state == ThreadState::TERMINATED => Err(svc::TERMINATION_REQUESTED),
            thread if !thread.is_suspended => Err(svc::INVALID_STATE),
            thread => Ok(thread),
        }
    }

    fn context(&mut self, thread_id: u64, groups: ThreadContextFlag) -> Result<ThreadContext> {
        if !ThreadContextFlag::ALL.contains(groups) {
            return Err(svc::INVALID_ENUM_VALUE);
        }
        let is_64_bit = self.flags.contains(CreateProcessParameterFlag::IS_64_BIT);
        let context = &self.stopped_thread(thread_id)?.context;
        let mut result = ThreadContext::default();
        copy_groups(&mut result, context, groups, is_64_bit);
        Ok(result)
    }

    fn set_context(
        &mut self,
        thread_id: u64,
        context: &ThreadContext,
        groups: ThreadContextFlag,
    ) -> Result {
        let steps = ThreadContextFlag::SET_SINGLE_STEP | ThreadContextFlag::CLEAR_SINGLE_STEP;
        if !(ThreadContextFlag::ALL | steps).contains(groups) || groups.contains(steps) {
            return Err(svc::INVALID_ENUM_VALUE);
        }
        let is_64_bit = self.flags.contains(CreateProcessParameterFlag::IS_64_BIT);
        let thread = self.stopped_thread(thread_id)?;
        if groups.intersects(steps) {
            thread.is_single_step = groups.contains(ThreadContextFlag::SET_SINGLE_STEP);
        }
        copy_groups(&mut thread.context, context, groups, is_64_bit);
        Ok(())
    }

    fn parameter(&mut self, thread_id: u64, parameter: DebugThreadParam) -> Result<(u64, u32)> {
        let is_attached = self.debugger.is_some();
        let thread = self.thread(thread_id).ok_or(svc::INVALID_THREAD_ID)?;
        if !is_attached {
            return Err(svc::PROCESS_TERMINATED);
        }
        Ok(match parameter {
            DebugThreadParam::PRIORITY => (0, thread.priority),
            DebugThreadParam::STATE => {
                let mut suspend = ThreadSuspend::empty();
                suspend.set(ThreadSuspend::DEBUG, thread.is_suspended);
                (thread.state.0.into(), suspend.bits())
            }
            DebugThreadParam::IDEAL_CORE | DebugThreadParam::CURRENT_CORE => (0, thread.core),
            DebugThreadParam::AFFINITY_MASK => (0, 1 << thread.core),
            _ => return Err(svc::INVALID_ENUM_VALUE),
        })
    }

    fn query(&mut self, address: u64) -> Result<MemoryInfo> {
        self.debugger()?;
        let is_there = |memory: &&OtherMemory| memory.range().contains(&address);
        if let Some(memory) = self.memory.iter().find(is_there) {
            return Ok(MemoryInfo {
                base_address: memory.address,
                size: memory.data.len() as u64,
                state: memory.state,
                attribute: memory.attribute,
                permission: memory.permission,
                ..MemoryInfo::default()
            });
        }
        let end = self.address_space_end();
        let ranges = || self.memory.iter().map(OtherMemory::range);
        let (first, last, state) = match address < end {
            true => (
                ranges()
                    .map(|range| range.end)
                    .filter(|end| *end <= address)
                    .max()
                    .unwrap_or(0),
                ranges()
                    .map(|range| range.start)
                    .filter(|start| *start > address)
                    .min()
                    .unwrap_or(end),
                MemoryState::FREE,
            ),
            // The size wraps, so that the end is the zero address.
            false => (end, 0, MemoryState::INACCESSIBLE),
        };
        Ok(MemoryInfo {
            base_address: first,
            size: last.wrapping_sub(first),
            state,
            ..MemoryInfo::default()
        })
    }

    fn address_space_end(&self) -> u64 {
        match self.flags.address_space() {
            CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39 => 1 << 39,
            CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_42 => 1 << 42,
            CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_36 => 1 << 36,
            _ => 1 << 32,
        }
    }

    /// Calls `copy` with the bytes of each mapping in a range, and their offset in the range.
    fn access(
        &mut self,
        address: u64,
        size: usize,
        permission: MemoryPermission,
        mut copy: impl FnMut(&mut [u8], usize),
    ) -> Result {
        if size == 0 {
            return Err(svc::INVALID_SIZE);
        }
        let end = address
            .checked_add(size as u64)
            .ok_or(svc::INVALID_CURRENT_MEMORY)?;
        self.debugger()?;
        if end > self.address_space_end() {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        let mut offset = 0;
        while offset < size {
            let address = address + offset as u64;
            let is_there = |memory: &&mut OtherMemory| memory.range().contains(&address);
            let memory = self
                .memory
                .iter_mut()
                .find(is_there)
                .filter(|memory| memory.is_code() || memory.permission.contains(permission))
                .ok_or(svc::INVALID_CURRENT_MEMORY)?;
            let start = (address - memory.address) as usize;
            let length = (memory.data.len() - start).min(size - offset);
            copy(&mut memory.data[start..start + length], offset);
            offset += length;
        }
        Ok(())
    }

    fn get_info(&self, kind: InfoType) -> Result<u64> {
        if let Some(value) = self.info.get(&kind) {
            return Ok(*value);
        }
        Ok(match kind {
            InfoType::PROGRAM_ID => self.program_id,
            InfoType::USER_EXCEPTION_CONTEXT_ADDRESS => self.user_exception_context_address,
            InfoType::DEBUGGER_ATTACHED => self.is_debugged().into(),
            InfoType::IS_APPLICATION => self
                .flags
                .contains(CreateProcessParameterFlag::IS_APPLICATION)
                .into(),
            _ => return Err(svc::INVALID_ENUM_VALUE),
        })
    }
}

fn copy_groups(
    to: &mut ThreadContext,
    from: &ThreadContext,
    groups: ThreadContextFlag,
    is_64_bit: bool,
) {
    if groups.contains(ThreadContextFlag::GENERAL) {
        let count = if is_64_bit { 29 } else { 13 };
        to.r[..count].copy_from_slice(&from.r[..count]);
    }
    if groups.contains(ThreadContextFlag::CONTROL) {
        if is_64_bit {
            (to.fp, to.lr, to.sp) = (from.fp, from.lr, from.sp);
        } else {
            to.r[13..15].copy_from_slice(&from.r[13..15]);
        }
        (to.pc, to.pstate, to.tpidr) = (from.pc, from.pstate, from.tpidr);
    }
    if groups.contains(ThreadContextFlag::FPU) {
        let count = if is_64_bit { 32 } else { 16 };
        to.v[..count].copy_from_slice(&from.v[..count]);
    }
    if groups.contains(ThreadContextFlag::FPU_CONTROL) {
        (to.fpcr, to.fpsr) = (from.fpcr, from.fpsr);
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Register {
    flags: u64,
    value: u64,
}

impl Register {
    fn is_enabled(self) -> bool {
        self.flags & 1 != 0
    }

    /// The breakpoint that has to match as well.
    fn linked(self) -> usize {
        (self.flags >> 16) as usize & 0xF
    }

    fn selects_byte(self, byte: u64) -> bool {
        self.flags >> (5 + byte) & 1 != 0
    }
}

/// The breakpoint and watchpoint registers of the cores.
#[derive(Clone, Debug, Default)]
pub struct DebugRegisters {
    cores: [[Register; 32]; CORE_COUNT],
}

impl DebugRegisters {
    const BREAK_POINTS: usize = 6;
    /// Only the last ones can compare the process.
    const CONTEXT_BREAK_POINTS: usize = 2;
    const WATCH_POINTS: usize = 4;
    const FIRST_WATCH_POINT: usize = HardwareBreakPointRegisterName::D0.0 as usize;

    const TYPE_SHIFT: u32 = 20;
    const LINKED_ADDRESS: u64 = 1;
    const LINKED_CONTEXT: u64 = 3;

    fn matches_process(&self, core: u32, register: Register, process_id: u64) -> bool {
        let context = self.cores[core as usize][register.linked()];
        context.is_enabled()
            && context.flags >> Self::TYPE_SHIFT & 0xF == Self::LINKED_CONTEXT
            && context.value == process_id & 0xFFFF_FFFF
    }

    /// Returns whether a core stops in front of the instruction at an address.
    pub fn breaks_at(&self, core: u32, process_id: u64, address: u64) -> bool {
        let break_points = &self.cores[core as usize][..Self::BREAK_POINTS];
        break_points.iter().any(|register| {
            register.is_enabled()
                && register.flags >> Self::TYPE_SHIFT & 0xF == Self::LINKED_ADDRESS
                && register.value == address & !3
                && register.selects_byte(address & 3)
                && self.matches_process(core, *register, process_id)
        })
    }

    /// Returns whether a core stops when an instruction accesses memory.
    pub fn watches(&self, core: u32, process_id: u64, range: Range<u64>, is_write: bool) -> bool {
        let access = if is_write { 1 << 4 } else { 1 << 3 };
        let matches = |register: &Register, address: u64| {
            let mask = (1 << (register.flags >> 24 & 0x1F)) - 1;
            (register.value ^ address) & !(mask | 7) == 0
                && (mask != 0 || register.selects_byte(address & 7))
        };
        let watch_points = &self.cores[core as usize][Self::FIRST_WATCH_POINT..];
        watch_points.iter().any(|register| {
            register.is_enabled()
                && register.flags & access != 0
                && range.clone().any(|address| matches(register, address))
                && self.matches_process(core, *register, process_id)
        })
    }
}

impl Kernel {
    fn other_process(&mut self, id: u64) -> Result<&mut OtherProcess> {
        let process = self.processes.get_mut(&id);
        process.ok_or(svc::INVALID_PROCESS_ID)
    }

    fn debugged(&mut self, debug: Handle) -> Result<&mut OtherProcess> {
        match self.object(debug)? {
            Object::Debug(id) => Ok(self.processes.get_mut(&id).unwrap()),
            _ => Err(svc::INVALID_HANDLE),
        }
    }

    pub fn add_process(&mut self, process: OtherProcess) {
        let id = process.id;
        let old = self.processes.insert(id, process);
        assert!(old.is_none() && id != super::PROCESS_ID, "the ID is in use");
    }

    pub fn with_process<R>(&mut self, id: u64, f: impl FnOnce(&mut OtherProcess) -> R) -> R {
        let result = f(self.other_process(id).expect("a process with this ID"));
        self.notify(Object::Debug(id));
        self.notify(Object::OtherProcess(id));
        result
    }

    pub fn is_debug_signaled(&self, id: u64) -> bool {
        let process = &self.processes[&id];
        let has_events = |debugger: &Debugger| !debugger.events.is_empty();
        process.is_terminated || process.debugger.as_ref().is_none_or(has_events)
    }

    pub fn on_debug_closed(&mut self, id: u64) {
        let process = self.processes.get_mut(&id).unwrap();
        process.detach();
        process.run(&self.debug_registers);
        self.notify(Object::OtherProcess(id));
    }

    pub fn debug_active_process(&mut self, id: u64) -> Result<u32> {
        if id == super::PROCESS_ID {
            return Err(svc::INVALID_STATE);
        }
        self.other_process(id)?.attach()?;
        Ok(self.add_handle(Object::Debug(id)))
    }

    pub fn break_debug_process(&mut self, debug: Handle) -> Result {
        let process = self.debugged(debug)?;
        let id = process.id;
        process.break_in()?;
        self.notify(Object::Debug(id));
        Ok(())
    }

    pub fn terminate_debug_process(&mut self, debug: Handle) -> Result {
        let id = self.debugged(debug)?.id;
        self.with_process(id, |process| {
            process.exit(ProcessExitReason::TERMINATE_PROCESS);
        });
        Ok(())
    }

    pub fn debug_event(&mut self, debug: Handle) -> Result<DebugEventInfo> {
        let debugger = self.debugged(debug)?.debugger.as_mut();
        let events = &mut debugger.ok_or(svc::PROCESS_TERMINATED)?.events;
        events.pop_front().ok_or(svc::NO_EVENT)
    }

    pub fn continue_debug_event(
        &mut self,
        debug: Handle,
        flags: ContinueFlag,
        thread_ids: &[u64],
    ) -> Result {
        const MAX_THREADS: usize = 0x60;
        let exclusive = ContinueFlag::CONTINUE_ALL | ContinueFlag::CONTINUE_OTHERS;
        if !ContinueFlag::ALL.contains(flags) || flags.contains(exclusive) {
            return Err(svc::INVALID_ENUM_VALUE);
        }
        if thread_ids.len() > MAX_THREADS {
            return Err(svc::OUT_OF_RANGE);
        }
        let core = self.current_core();
        let process = self.debugged(debug)?;
        let id = process.id;
        process.resume(flags, thread_ids, core)?;
        self.processes
            .get_mut(&id)
            .unwrap()
            .run(&self.debug_registers);
        self.notify(Object::Debug(id));
        self.notify(Object::OtherProcess(id));
        Ok(())
    }

    /// Fills the list and returns how many processes there are.
    pub fn process_list(&self, ids: &mut [u64]) -> usize {
        let others = self.processes.values();
        let others = others.filter(|process| !process.is_terminated);
        let mut all: Vec<_> = others.map(|process| process.id).collect();
        all.push(super::PROCESS_ID);
        all.sort_unstable();
        fill(ids, &all)
    }

    pub fn thread_list(&mut self, ids: &mut [u64], debug: Handle) -> Result<usize> {
        let process = match self.object(debug)? {
            Object::Debug(id) if self.processes[&id].is_debugged() => &self.processes[&id],
            Object::Debug(_) => return Err(svc::PROCESS_TERMINATED),
            Object::OtherProcess(id) => &self.processes[&id],
            _ => return Err(svc::INVALID_HANDLE),
        };
        let all: Vec<_> = process.threads.iter().map(|thread| thread.id).collect();
        Ok(fill(ids, &all))
    }

    pub fn debug_thread_context(
        &mut self,
        debug: Handle,
        thread_id: u64,
        groups: ThreadContextFlag,
    ) -> Result<ThreadContext> {
        self.debugged(debug)?.context(thread_id, groups)
    }

    pub fn set_debug_thread_context(
        &mut self,
        debug: Handle,
        thread_id: u64,
        context: &ThreadContext,
        groups: ThreadContextFlag,
    ) -> Result {
        let process = self.debugged(debug)?;
        process.set_context(thread_id, context, groups)
    }

    pub fn query_debug_process_memory(
        &mut self,
        debug: Handle,
        address: u64,
    ) -> Result<MemoryInfo> {
        self.debugged(debug)?.query(address)
    }

    pub fn read_debug_process_memory(
        &mut self,
        buffer: &mut [u8],
        debug: Handle,
        address: u64,
    ) -> Result {
        let size = buffer.len();
        let copy = |memory: &mut [u8], offset: usize| {
            buffer[offset..offset + memory.len()].copy_from_slice(memory);
        };
        self.debugged(debug)?
            .access(address, size, MemoryPermission::READ, copy)
    }

    pub fn write_debug_process_memory(
        &mut self,
        debug: Handle,
        buffer: &[u8],
        address: u64,
    ) -> Result {
        let copy = |memory: &mut [u8], offset: usize| {
            memory.copy_from_slice(&buffer[offset..offset + memory.len()]);
        };
        self.debugged(debug)?
            .access(address, buffer.len(), MemoryPermission::READ_WRITE, copy)
    }

    pub fn debug_thread_param(
        &mut self,
        debug: Handle,
        thread_id: u64,
        parameter: DebugThreadParam,
    ) -> Result<(u64, u32)> {
        self.debugged(debug)?.parameter(thread_id, parameter)
    }

    /// Sets a register of the core that the current thread runs on.
    pub fn set_hardware_break_point(
        &mut self,
        which: HardwareBreakPointRegisterName,
        flags: u64,
        mut value: u64,
    ) -> Result {
        const FORBIDDEN_FOR_BREAK_POINTS: u64 = 0xFFFF_FFFF_FF80_FE1E;
        const FORBIDDEN_FOR_WATCH_POINTS: u64 = 0xFFFF_FFFF_00F0_E006;
        const IS_LINKED: u64 = 1 << 20;
        const IS_CONTEXT: u64 = 1 << 21;
        const IS_MISMATCH: u64 = 1 << 22;

        let index = which.0 as usize;
        let is_enabled = flags & 1 != 0;
        let break_points = 0..DebugRegisters::BREAK_POINTS;
        let watch_points = DebugRegisters::FIRST_WATCH_POINT
            ..DebugRegisters::FIRST_WATCH_POINT + DebugRegisters::WATCH_POINTS;
        if which.0 > HardwareBreakPointRegisterName::D15.0 {
            return Err(svc::INVALID_ENUM_VALUE);
        } else if break_points.contains(&index) {
            if is_enabled {
                if flags & FORBIDDEN_FOR_BREAK_POINTS != 0 || flags & (IS_LINKED | IS_CONTEXT) == 0
                {
                    return Err(svc::INVALID_COMBINATION);
                }
                if flags & IS_CONTEXT != 0 {
                    if index < break_points.end - DebugRegisters::CONTEXT_BREAK_POINTS {
                        return Err(svc::NOT_SUPPORTED);
                    }
                    if flags & IS_MISMATCH != 0 {
                        return Err(svc::INVALID_COMBINATION);
                    }
                    let process = self.debugged(Handle(value as u32))?;
                    process.debugger()?;
                    value = process.id & 0xFFFF_FFFF;
                }
            }
        } else if watch_points.contains(&index) {
            if is_enabled && flags & FORBIDDEN_FOR_WATCH_POINTS != 0 {
                return Err(svc::INVALID_COMBINATION);
            }
        } else {
            return Err(svc::NOT_SUPPORTED);
        }
        let core = self.current_core() as usize;
        self.debug_registers.cores[core][index] = match is_enabled {
            true => Register { flags, value },
            false => Register::default(),
        };
        Ok(())
    }

    /// Returns a property of the process behind a handle, or `None` if it is this one.
    pub fn other_process_info(&self, handle: Handle, kind: InfoType) -> Option<Result<u64>> {
        match self.object(handle) {
            Ok(Object::Debug(id) | Object::OtherProcess(id)) => {
                Some(self.processes[&id].get_info(kind))
            }
            _ => None,
        }
    }
}

fn fill(ids: &mut [u64], all: &[u64]) -> usize {
    for (id, value) in ids.iter_mut().zip(all) {
        *id = *value;
    }
    all.len()
}
