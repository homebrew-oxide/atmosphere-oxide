// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The program that is debugged.

use core::array;

use ams_osdbg::{DebuggedProcess, ThreadInfo, ThreadName};
use ams_pm::DebugMonitor;
use ams_results::{Result, svc};
use ams_svc_user::aarch64::ThreadContext;
use ams_svc_user::lp64::DebugEventInfo;
use ams_svc_user::{
    ContinueFlag, CreateProcessParameterFlag, DebugEventFlag, DebugException, DebugInfo,
    DebugThreadParam, Handle, InfoType, MemoryInfo, MemoryPermission, MemoryState,
    MesosphereMetaInfo, OwnedHandle, ThreadContextFlag, break_debug_process, continue_debug_event,
    debug_event, debug_thread_context, debug_thread_param, info, process_id,
    query_debug_process_memory, read_debug_process_memory, set_debug_thread_context,
    terminate_debug_process, write_debug_process_memory,
};

use crate::branch::{self, Next};
use crate::debug_registers::{Access, DebugRegisters};
use crate::signal::Signal;
use crate::text::until_zero;

#[doc(alias = "ThreadCountMax")]
pub const MAX_THREADS: usize = 0x100;
#[doc(alias = "ModuleCountMax")]
const MAX_MODULES: usize = 0x60;

const MAX_SOFTWARE_BREAKPOINTS: usize = 0x80;
const MAX_HARDWARE_BREAKPOINTS: usize = 0x10;

/// The instructions of software breakpoints. The processor does not know any of them.
const BREAK_AARCH64: [u8; 4] = [0xFF, 0xFF, 0xFF, 0xE7];
const BREAK_ARM: [u8; 4] = [0xFE, 0xDE, 0xFF, 0xE7];
const BREAK_THUMB: [u8; 2] = [0x80, 0xB6];

const MAX_MODULE_NAME_SIZE: usize = 0x200;

/// An executable or a library in the memory of the program.
#[doc(alias = "ModuleDefinition")]
#[derive(Clone, Copy, Debug)]
pub struct Module {
    pub address: u64,
    pub size: u64,
    name: [u8; MAX_MODULE_NAME_SIZE],
}

impl Module {
    const EMPTY: Self = Self {
        address: 0,
        size: 0,
        name: [0; MAX_MODULE_NAME_SIZE],
    };

    /// Returns the name of the file without its directory.
    pub fn name(&self) -> &[u8] {
        let path = until_zero(&self.name[..MAX_MODULE_NAME_SIZE - 1]);
        path.rsplit(|character| matches!(character, b'/' | b'\\'))
            .next()
            .unwrap_or_default()
    }

    /// Returns what the name lacks to be the one of a file with symbols.
    pub fn extension(&self) -> &'static str {
        let name = self.name();
        let is_complete = name.len() >= 5 && (name.ends_with(b".elf") || name.ends_with(b".nss"));
        if is_complete { "" } else { ".elf" }
    }
}

/// A part of the address space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Region {
    pub address: u64,
    pub size: u64,
}

impl Region {
    /// Returns the last address.
    pub fn last(self) -> u64 {
        self.address.wrapping_add(self.size).wrapping_sub(1)
    }
}

/// Facts about the program that the kernel and the process manager tell.
#[derive(Clone, Copy, Debug, Default)]
pub struct Description {
    pub program_id: u64,
    pub is_application: bool,
    pub is_homebrew_loader: bool,
    pub alias: Region,
    pub heap: Region,
    pub aslr: Region,
    pub stack: Region,
}

impl Description {
    const EMPTY: Self = Self {
        program_id: 0,
        is_application: false,
        is_homebrew_loader: false,
        alias: Region {
            address: 0,
            size: 0,
        },
        heap: Region {
            address: 0,
            size: 0,
        },
        aslr: Region {
            address: 0,
            size: 0,
        },
        stack: Region {
            address: 0,
            size: 0,
        },
    };

    fn collect(&mut self, process: Handle) -> Result {
        let get = |kind| info(kind, process, 0);
        let region = |address, size| -> Result<Region> {
            Ok(Region {
                address: get(address)?,
                size: get(size)?,
            })
        };
        let mut found = Self {
            alias: region(InfoType::ALIAS_REGION_ADDRESS, InfoType::ALIAS_REGION_SIZE)?,
            heap: region(InfoType::HEAP_REGION_ADDRESS, InfoType::HEAP_REGION_SIZE)?,
            aslr: region(InfoType::ASLR_REGION_ADDRESS, InfoType::ASLR_REGION_SIZE)?,
            stack: region(InfoType::STACK_REGION_ADDRESS, InfoType::STACK_REGION_SIZE)?,
            ..*self
        };
        if found.program_id == 0 {
            found.program_id = get(InfoType::PROGRAM_ID)?;
        }
        found.is_application = get(InfoType::IS_APPLICATION)? != 0;
        *self = found;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
struct Thread {
    id: u64,
    /// It is `None` if the thread is not from a known library.
    info: Option<ThreadInfo>,
}

#[derive(Clone, Copy, Debug)]
struct SoftwareBreakpoint {
    address: u64,
    size: usize,
    original: [u8; 4],
    is_step: bool,
}

#[derive(Clone, Copy, Debug)]
struct Watchpoint {
    address: u64,
    size: u64,
    access: Access,
}

/// The state of a program that is debugged, or of none.
#[derive(Debug)]
pub struct DebugProcess {
    registers: &'static DebugRegisters,
    debug: Option<OwnedHandle>,
    /// Whether the debugger can use the process.
    is_attached: bool,
    process_id: u64,
    name: [u8; 12],
    flags: CreateProcessParameterFlag,
    is_running: bool,
    description: Description,

    threads: [Option<Thread>; MAX_THREADS],
    last_thread_id: u64,
    /// The thread that the debugger chose, for commands that do not name one.
    thread_id_override: u64,
    preferred_thread_id: u64,
    pub last_signal: Signal,

    modules: [Module; MAX_MODULES],
    module_count: usize,

    software_breakpoints: [Option<SoftwareBreakpoint>; MAX_SOFTWARE_BREAKPOINTS],
    /// The addresses in the registers.
    hardware_breakpoints: [Option<u64>; MAX_HARDWARE_BREAKPOINTS],
    watchpoints: [Option<Watchpoint>; MAX_HARDWARE_BREAKPOINTS],
    is_stepping: bool,
}

impl DebugProcess {
    pub const fn new(registers: &'static DebugRegisters) -> Self {
        Self {
            registers,
            debug: None,
            is_attached: false,
            process_id: 0,
            name: [0; 12],
            flags: CreateProcessParameterFlag::empty(),
            is_running: false,
            description: Description::EMPTY,
            threads: [None; MAX_THREADS],
            last_thread_id: 0,
            thread_id_override: 0,
            preferred_thread_id: 0,
            last_signal: Signal::None,
            modules: [Module::EMPTY; MAX_MODULES],
            module_count: 0,
            software_breakpoints: [None; MAX_SOFTWARE_BREAKPOINTS],
            hardware_breakpoints: [None; MAX_HARDWARE_BREAKPOINTS],
            watchpoints: [None; MAX_HARDWARE_BREAKPOINTS],
            is_stepping: false,
        }
    }

    pub fn debug(&self) -> Result<Handle> {
        let debug = self.debug.as_ref().ok_or(svc::INVALID_HANDLE)?;
        Ok(debug.raw())
    }

    #[doc(alias = "HasDebugProcess")]
    pub fn is_attached(&self) -> bool {
        self.is_attached
    }

    pub fn process_id(&self) -> u64 {
        self.process_id
    }

    #[doc(alias = "GetProcessName")]
    pub fn name(&self) -> &[u8] {
        until_zero(&self.name)
    }

    pub fn is_64_bit(&self) -> bool {
        self.flags.contains(CreateProcessParameterFlag::IS_64_BIT)
    }

    pub fn description(&self) -> &Description {
        &self.description
    }

    pub fn modules(&self) -> &[Module] {
        &self.modules[..self.module_count]
    }

    /// Takes the handle of a process. The process is ready for the debugger after
    /// [`Self::take_initial_event`] returned true.
    pub fn begin_attach(&mut self, debug: OwnedHandle) {
        self.detach();
        self.debug = Some(debug);
        self.threads.fill(None);
        (self.last_thread_id, self.thread_id_override) = (0, 0);
        self.preferred_thread_id = 0;
        self.is_stepping = false;
    }

    /// Handles one of the events that describe the process to a new debugger. Returns whether it
    /// was the last one.
    #[doc(alias = "Start")]
    pub fn take_initial_event(&mut self, is_started: &mut bool) -> Result<bool> {
        let event = self.next_event()?;
        match event.info() {
            Some(DebugInfo::Exception { specific, .. })
                if specific.kind() == DebugException::DEBUGGER_ATTACHED =>
            {
                *is_started = true;
            }
            Some(DebugInfo::ExitProcess { .. }) => return Err(svc::PROCESS_TERMINATED),
            _ => {}
        }
        Ok(*is_started && self.threads.iter().any(Option::is_some))
    }

    /// Collects what the debugger can ask for, and lets it use the process.
    pub fn complete_attach(&mut self, monitor: &DebugMonitor) -> Result {
        let debug = self.debug()?;
        self.is_running = false;
        self.collect_modules();
        self.process_id = process_id(debug)?;
        self.describe(monitor, debug);
        self.is_attached = true;
        Ok(())
    }

    pub fn detach(&mut self) {
        if self.is_attached {
            self.clear_software_breakpoints(|_| true);
            for index in 0..MAX_HARDWARE_BREAKPOINTS {
                if self.hardware_breakpoints[index].take().is_some() {
                    let _ = self.registers.clear_breakpoint(index);
                }
                if self.watchpoints[index].take().is_some() {
                    let _ = self.registers.clear_watchpoint(index);
                }
            }
        }
        self.is_attached = false;
        self.debug = None;
    }

    #[doc(alias = "CollectProcessInfo")]
    fn describe(&mut self, monitor: &DebugMonitor, debug: Handle) {
        let details = monitor.process_info(self.process_id).ok();
        let mut description = Description::EMPTY;
        if let Some(details) = &details {
            description.program_id = details.location.program_id.0;
            description.is_homebrew_loader = details.override_status.is_hbl();
        }
        // Before 6.0.0, the kernel does not tell these facts for the handle of a debugger.
        if description.collect(debug).is_err()
            && let Some(process) = details.and_then(|details| details.handle)
        {
            let _ = description.collect(process.raw());
        }
        self.description = description;
    }

    pub fn collect_modules(&mut self) {
        self.module_count = 0;
        let mut address = 0;
        while let Ok(memory) = self.query_memory(address) {
            let is_code = matches!(memory.state, MemoryState::CODE | MemoryState::ALIAS_CODE);
            if is_code
                && memory.permission == MemoryPermission::READ_EXECUTE
                && self.module_count < MAX_MODULES
            {
                let mut module = Module {
                    address: memory.base_address,
                    size: memory.size,
                    ..Module::EMPTY
                };
                self.read_module_name(&mut module);
                self.modules[self.module_count] = module;
                self.module_count += 1;
            }

            let next = memory.base_address.wrapping_add(memory.size);
            if memory.state == MemoryState::INACCESSIBLE || next <= address {
                break;
            }
            address = next;
        }
    }

    /// Reads the path at the start of the data behind the code.
    fn read_module_name(&self, module: &mut Module) {
        let mut data = [0; 8 + MAX_MODULE_NAME_SIZE];
        let end = module.address + module.size;
        if self.read_memory(&mut data, end).is_err() {
            return;
        }
        let number = |offset| i32::from_le_bytes(array::from_fn(|index| data[offset + index]));
        let (zero, size) = (number(0), number(4));
        if zero == 0 && size > 0 {
            let size = (size as usize).min(MAX_MODULE_NAME_SIZE);
            module.name[..size].copy_from_slice(&data[8..][..size]);
        }
    }

    pub fn read_memory(&self, buffer: &mut [u8], address: u64) -> Result {
        read_debug_process_memory(buffer, self.debug()?, address)
    }

    #[allow(unsafe_code)]
    pub fn write_memory(&self, data: &[u8], address: u64) -> Result {
        // SAFETY: The kernel does not let a process debug itself, so this is other memory.
        unsafe { write_debug_process_memory(self.debug()?, data, address) }
    }

    pub fn query_memory(&self, address: u64) -> Result<MemoryInfo> {
        let (memory, _) = query_debug_process_memory(self.debug()?, address)?;
        Ok(memory)
    }

    #[doc(alias = "GetThreadContext")]
    pub fn context(&self, thread_id: u64, groups: ThreadContextFlag) -> Result<ThreadContext> {
        debug_thread_context(self.debug()?, thread_id, groups)
    }

    #[doc(alias = "SetThreadContext")]
    #[allow(unsafe_code)]
    pub fn set_context(
        &self,
        thread_id: u64,
        context: &ThreadContext,
        groups: ThreadContextFlag,
    ) -> Result {
        // SAFETY: The kernel does not let a process debug itself, so this is another thread.
        unsafe { set_debug_thread_context(self.debug()?, thread_id, context, groups) }
    }

    #[doc(alias = "GetThreadCurrentCore")]
    pub fn current_core(&self, thread_id: u64) -> Result<u32> {
        let parameter = DebugThreadParam::CURRENT_CORE;
        let (_, core) = debug_thread_param(self.debug()?, thread_id, parameter)?;
        Ok(core)
    }

    #[doc(alias = "GetThreadList")]
    pub fn thread_ids(&self) -> impl Iterator<Item = u64> {
        self.threads.iter().flatten().map(|thread| thread.id)
    }

    /// Returns the name of a thread, or `None` if the thread has no record to find it.
    pub fn thread_name(&self, thread_id: u64) -> Option<ThreadName> {
        let mut threads = self.threads.iter().flatten();
        let info = threads.find(|thread| thread.id == thread_id)?.info?;
        let target = DebuggedProcess(self.debug().ok()?);
        Some(info.name(&target).unwrap_or_else(|_| info.default_name()))
    }

    /// Returns the thread of the last event, or else the first one.
    pub fn last_thread_id(&mut self) -> u64 {
        if self.last_thread_id == 0 {
            let first = self.thread_ids().next();
            self.set_last_thread_id(first.unwrap_or(0));
        }
        self.last_thread_id
    }

    pub fn set_last_thread_id(&mut self, thread_id: u64) {
        self.last_thread_id = thread_id;
        self.thread_id_override = thread_id;
    }

    /// Returns the thread that commands without a thread mean.
    #[doc(alias = "GetThreadIdOverride")]
    pub fn selected_thread_id(&mut self) -> u64 {
        let last = self.last_thread_id();
        match self.thread_id_override {
            0 => last,
            thread_id => thread_id,
        }
    }

    #[doc(alias = "SetThreadIdOverride")]
    pub fn select_thread(&mut self, thread_id: u64) {
        self.thread_id_override = thread_id;
        self.preferred_thread_id = thread_id;
    }

    /// Returns the thread to show after the debugger stopped the process.
    #[doc(alias = "GetPreferredDebuggerBreakThreadId")]
    pub fn thread_id_for_break(&mut self) -> u64 {
        let preferred = self.preferred_thread_id;
        match self.context(preferred, ThreadContextFlag::CONTROL) {
            Ok(_) if preferred != 0 => preferred,
            _ => self.last_thread_id(),
        }
    }

    /// Takes the next event from the kernel and keeps track of the threads.
    #[doc(alias = "GetProcessDebugEvent")]
    pub fn next_event(&mut self) -> Result<DebugEventInfo> {
        let event = debug_event(self.debug()?)?;
        match event.info() {
            Some(DebugInfo::CreateProcess { name, flags, .. }) => {
                self.name = name;
                self.flags = CreateProcessParameterFlag::from_bits_retain(flags);
            }
            Some(DebugInfo::CreateThread { tls_address, .. }) => {
                self.add_thread(event.thread_id, tls_address);
            }
            Some(DebugInfo::ExitThread { .. }) => self.remove_thread(event.thread_id),
            _ => {}
        }
        if event.flags & DebugEventFlag::STOPPED.bits() != 0 {
            self.is_running = false;
        }
        Ok(event)
    }

    #[doc(alias = "ThreadCreate")]
    fn add_thread(&mut self, id: u64, thread_local_region: u64) {
        let Some(place) = self.threads.iter().position(Option::is_none) else {
            return;
        };
        let info = self.debug().and_then(|debug| {
            ThreadInfo::new(&DebuggedProcess(debug), self.flags, id, thread_local_region)
        });
        self.threads[place] = Some(Thread {
            id,
            info: info.ok(),
        });
        self.set_last_thread_id(id);
        self.last_signal = Signal::BreakpointTrap;
    }

    #[doc(alias = "ThreadExit")]
    fn remove_thread(&mut self, id: u64) {
        let is_same = |thread: &mut Thread| thread.id == id;
        let mut threads = self.threads.iter_mut();
        if threads.any(|thread| thread.take_if(is_same).is_some()) {
            self.set_last_thread_id(id);
            self.last_signal = Signal::BreakpointTrap;
        }
    }

    /// Lets one thread run, or all of them.
    #[doc(alias = "Continue")]
    pub fn resume(&mut self, thread_id: Option<u64>) -> Result {
        let flags = ContinueFlag::EXCEPTION_HANDLED | ContinueFlag::ENABLE_EXCEPTION_EVENT;
        let (flags, thread_id) = match thread_id {
            Some(thread_id) => (flags, thread_id),
            None => (flags | ContinueFlag::CONTINUE_ALL, 0),
        };
        continue_debug_event(self.debug()?, flags, &[thread_id])?;
        self.is_running = true;
        self.set_last_thread_id(0);
        self.last_signal = Signal::None;
        Ok(())
    }

    #[doc(alias = "Break")]
    pub fn interrupt(&self) -> Result {
        match self.is_running {
            true => break_debug_process(self.debug()?),
            false => Ok(()),
        }
    }

    pub fn terminate(&mut self) {
        if self.is_attached {
            // The process may be gone already.
            let _ = self.debug().and_then(terminate_debug_process);
            self.detach();
        }
    }

    /// Prepares a thread to stop after one instruction.
    pub fn step(&mut self, thread_id: u64) -> Result {
        let context = self.context(thread_id, ThreadContextFlag::CONTROL)?;
        self.is_stepping = true;
        if can_step() {
            return self.set_context(thread_id, &context, ThreadContextFlag::SET_SINGLE_STEP);
        }

        let Next { following, target } = self.next_addresses(thread_id, context.pc);
        let result = [following, target]
            .into_iter()
            .flatten()
            .try_for_each(|address| self.set_software_breakpoint(address, 4, true));
        if result.is_err() {
            self.clear_step();
        }
        result
    }

    #[doc(alias = "GetBranchTarget")]
    fn next_addresses(&self, thread_id: u64, address: u64) -> Next {
        let mut instruction = [0; 4];
        if !self.is_64_bit() || self.read_memory(&mut instruction, address).is_err() {
            return Next::following(address);
        }
        branch::next(address, u32::from_le_bytes(instruction), |register| {
            let groups = ThreadContextFlag::GENERAL | ThreadContextFlag::CONTROL;
            let context = self.context(thread_id, groups).ok()?;
            Some(match register {
                0..=28 => context.r[register],
                29 => context.fp,
                30 => context.lr,
                _ => context.sp,
            })
        })
    }

    pub fn clear_step(&mut self) {
        if self.is_stepping {
            self.clear_software_breakpoints(|breakpoint| breakpoint.is_step);
            self.is_stepping = false;
        }
    }

    #[doc(alias = "SetBreakPoint")]
    pub fn set_software_breakpoint(&mut self, address: u64, size: usize, is_step: bool) -> Result {
        let free = self.software_breakpoints.iter().position(Option::is_none);
        let free = free.ok_or(svc::OUT_OF_HANDLES)?;
        let instruction: &[u8] = match (size, self.is_64_bit()) {
            (4, true) => &BREAK_AARCH64,
            (4, false) => &BREAK_ARM,
            (2, false) => &BREAK_THUMB,
            _ => return Err(svc::INVALID_ARGUMENT),
        };
        let mut original = [0; 4];
        self.read_memory(&mut original[..size], address)?;
        self.write_memory(instruction, address)?;
        self.software_breakpoints[free] = Some(SoftwareBreakpoint {
            address,
            size,
            original,
            is_step,
        });
        Ok(())
    }

    fn clear_software_breakpoints(&mut self, is_chosen: impl Fn(&SoftwareBreakpoint) -> bool) {
        // A later breakpoint at the same address has the instruction of the earlier one.
        for index in (0..MAX_SOFTWARE_BREAKPOINTS).rev() {
            let breakpoint = &mut self.software_breakpoints[index];
            if let Some(breakpoint) = breakpoint.take_if(|breakpoint| is_chosen(breakpoint)) {
                let original = &breakpoint.original[..breakpoint.size];
                // The memory may be gone, for example with a library.
                let _ = self.write_memory(original, breakpoint.address);
            }
        }
    }

    #[doc(alias = "ClearBreakPoint")]
    pub fn clear_software_breakpoint(&mut self, address: u64) {
        self.clear_software_breakpoints(|breakpoint| {
            breakpoint.address == address && !breakpoint.is_step
        });
    }

    #[doc(alias = "SetHardwareBreakPoint")]
    pub fn set_hardware_breakpoint(&mut self, address: u64) -> Result {
        let debug = self.debug.as_ref().ok_or(svc::INVALID_HANDLE)?;
        let count = self.registers.breakpoints().end;
        let mut slots = self.hardware_breakpoints.iter().take(count);
        let index = slots.position(Option::is_none).ok_or(svc::OUT_OF_HANDLES)?;
        self.registers.set_breakpoint(index, debug, address)?;
        self.hardware_breakpoints[index] = Some(address);
        Ok(())
    }

    #[doc(alias = "ClearHardwareBreakPoint")]
    pub fn clear_hardware_breakpoint(&mut self, address: u64) {
        let mut slots = self.hardware_breakpoints.iter();
        if let Some(index) = slots.position(|slot| *slot == Some(address)) {
            self.hardware_breakpoints[index] = None;
            let _ = self.registers.clear_breakpoint(index);
        }
    }

    #[doc(alias = "SetWatchPoint")]
    pub fn set_watchpoint(&mut self, address: u64, size: u64, access: Access) -> Result {
        let debug = self.debug.as_ref().ok_or(svc::INVALID_HANDLE)?;
        let index = self.watchpoints.iter().position(Option::is_none);
        let index = index.ok_or(svc::OUT_OF_HANDLES)?;
        self.registers
            .set_watchpoint(index, debug, address, size, access)?;
        self.watchpoints[index] = Some(Watchpoint {
            address,
            size,
            access,
        });
        Ok(())
    }

    #[doc(alias = "ClearWatchPoint")]
    pub fn clear_watchpoint(&mut self, address: u64) -> Result {
        let is_there = |slot: &Option<Watchpoint>| slot.is_some_and(|slot| slot.address == address);
        match self.watchpoints.iter().position(is_there) {
            Some(index) => {
                self.watchpoints[index] = None;
                self.registers.clear_watchpoint(index)
            }
            None => Ok(()),
        }
    }

    /// Returns the accesses that the watchpoint at an address waits for.
    #[doc(alias = "GetWatchPointInfo")]
    pub fn watched_access(&self, address: u64) -> Option<Access> {
        let mut watchpoints = self.watchpoints.iter().flatten();
        watchpoints
            .find(|range| (range.address..range.address + range.size).contains(&address))
            .map(|watchpoint| watchpoint.access)
    }
}

/// Returns whether the kernel can let a thread run one instruction.
fn can_step() -> bool {
    let kind = MesosphereMetaInfo::IS_SINGLE_STEP_ENABLED.0;
    info(InfoType::MESOSPHERE_META, Handle::INVALID, kind).is_ok_and(|value| value != 0)
}
