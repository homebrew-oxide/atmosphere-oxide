// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Attaches to applications and changes their memory.

use alloc::boxed::Box;
use alloc::format;
use core::fmt;
use core::iter;

use ams_dmnt::{CheatProcessMetadata, FrozenAddressEntry, MemoryRegionExtents};
use ams_fs::{File, OpenMode, WriteOption};
use ams_fs_client::{create_directory, open_file};
use ams_ldr::ModuleInfo;
use ams_os::thread::system::{
    DMNT_CHEAT_DEBUG_EVENTS, DMNT_CHEAT_DETECT, DMNT_CHEAT_VIRTUAL_MACHINE,
};
use ams_os::thread::{ThreadStorage, sleep};
use ams_os::{ClearMode, Event, KernelEvent, Mutex, MutexGuard, expect_success};
use ams_results::dmnt::cheat::CHEAT_NOT_ATTACHED;
use ams_results::{Result, svc};
use ams_svc_user::{
    Handle, InfoType, MemoryInfo, MemoryPermission, OwnedHandle, break_debug_process,
    cancel_synchronization, debug_active_process, info, process_id, query_debug_process_memory,
    read_debug_process_memory, wait_synchronization_single, write_debug_process_memory,
};
use ams_util::TimeSpan;

use crate::cheats::{CheatList, Toggles};
use crate::continuer::Continuer;
use crate::frozen::FrozenAddresses;
use crate::machine::{Environment, Machine};

const THREAD_STACK_SIZE: usize = 0x4000;

/// Files with cheats must be smaller than this.
const BUFFER_SIZE: usize = 0x10000;

const RUNS_PER_SECOND: i64 = 12;

/// The application with the debugger attached to it.
#[derive(Debug)]
pub(crate) struct Process {
    debug: Option<OwnedHandle>,
    pub metadata: CheatProcessMetadata,
    /// Whether a cheat or a client stopped the application.
    #[doc(alias = "m_broken_unsafe")]
    is_paused: bool,
    pub frozen: FrozenAddresses,
}

impl Process {
    fn debug(&self) -> Handle {
        self.debug
            .as_ref()
            .map_or(Handle::INVALID, OwnedHandle::raw)
    }

    pub fn read(&self, address: u64, buffer: &mut [u8]) -> Result {
        read_debug_process_memory(buffer, self.debug(), address)
    }

    /// Writes memory, but frozen addresses get their old value back.
    #[allow(unsafe_code)]
    pub fn write(&self, address: u64, data: &[u8]) -> Result {
        // SAFETY: The kernel does not let a process debug itself, so this is other memory.
        unsafe { write_debug_process_memory(self.debug(), data, address) }
    }

    pub fn query(&self, address: u64) -> Result<MemoryInfo> {
        query_debug_process_memory(self.debug(), address).map(|(info, _)| info)
    }

    /// Returns the mappings that the application can access.
    pub fn mappings(&self) -> impl Iterator<Item = MemoryInfo> {
        let mut next = Some(0);
        iter::from_fn(move || {
            let info = self.query(next?).ok()?;
            next = info.base_address.checked_add(info.size);
            Some(info)
        })
        .filter(|info| info.permission != MemoryPermission::NONE)
    }
}

pub(crate) struct State {
    pub process: Process,
    pub cheats: CheatList,
    pub machine: Machine,
    /// Whether the machine has an old program.
    #[doc(alias = "m_needs_reload_vm")]
    pub needs_reload: bool,
    /// Whether to write the file with the toggles when the application ends.
    #[doc(alias = "m_should_save_cheat_toggles")]
    saves_toggles: bool,
    debug_events_thread: Option<Handle>,
    /// Memory for files, and for copies between the application and clients.
    #[doc(alias = "g_text_file_buffer")]
    pub buffer: [u8; BUFFER_SIZE],
}

/// The large part of a [`CheatManager`], for a `static`.
pub struct CheatMemory {
    state: Mutex<State>,
    /// Is signaled when there is a new process.
    #[doc(alias = "m_debug_events_event")]
    attached: Event,
    /// Stays signaled unless the application is paused.
    #[doc(alias = "m_unsafe_break_event")]
    resumed: Event,
    continuer: Continuer,
    detect_thread: ThreadStorage<THREAD_STACK_SIZE>,
    debug_events_thread: ThreadStorage<THREAD_STACK_SIZE>,
    machine_thread: ThreadStorage<THREAD_STACK_SIZE>,
}

impl CheatMemory {
    #[expect(clippy::new_without_default, reason = "it is too large for the stack")]
    #[expect(clippy::large_unopt_stack_frames, reason = "it runs at compile time")]
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                process: Process {
                    debug: None,
                    metadata: CheatProcessMetadata::EMPTY,
                    is_paused: false,
                    frozen: FrozenAddresses::new(),
                },
                cheats: CheatList::new(),
                machine: Machine::new(),
                needs_reload: false,
                saves_toggles: false,
                debug_events_thread: None,
                buffer: [0; BUFFER_SIZE],
            }),
            attached: Event::new(false, ClearMode::Auto),
            resumed: Event::new(false, ClearMode::Manual),
            continuer: Continuer::new(),
            detect_thread: ThreadStorage::new(),
            debug_events_thread: ThreadStorage::new(),
            machine_thread: ThreadStorage::new(),
        }
    }
}

impl fmt::Debug for CheatMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CheatMemory").finish_non_exhaustive()
    }
}

/// What the user can set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Whether cheats run if there is no file that says otherwise.
    #[doc(alias = "dmnt_cheats_enabled_by_default")]
    pub enables_cheats: bool,
    /// Whether to remember which cheats run, even if the user has no file for it yet.
    #[doc(alias = "dmnt_always_save_cheat_toggles")]
    pub always_saves_toggles: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            enables_cheats: true,
            always_saves_toggles: false,
        }
    }
}

type Keys = dyn Fn() -> Result<u64> + Send + Sync;

/// Runs cheats on applications, and is the service `dmnt:cht`.
#[doc(alias = "CheatProcessManager")]
pub struct CheatManager {
    memory: &'static CheatMemory,
    monitor: ams_pm::DebugMonitor,
    loader: ams_ldr::DebugMonitor,
    keys_held: Box<Keys>,
    options: Options,
    /// Is signaled for clients when the process changes.
    pub(crate) process_event: KernelEvent,
}

impl fmt::Debug for CheatManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CheatManager")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

/// Aborts if something fails while an application waits for its start.
#[doc(alias = "R_ABORT_UNLESS_IF_NEW_PROCESS")]
fn check<T>(result: Result<T>, is_launch: bool) -> Result<T> {
    match is_launch {
        true => Ok(expect_success(result)),
        false => result,
    }
}

impl CheatManager {
    /// `keys_held` returns the buttons that are down on any controller.
    pub fn new(
        memory: &'static CheatMemory,
        monitor: ams_pm::DebugMonitor,
        loader: ams_ldr::DebugMonitor,
        keys_held: Box<Keys>,
        options: Options,
    ) -> Result<Self> {
        Ok(Self {
            memory,
            monitor,
            loader,
            keys_held,
            options,
            process_event: KernelEvent::create(ClearMode::Auto)?,
        })
    }

    /// Starts the threads, which run as long as the program.
    #[doc(alias = "InitializeCheatManager")]
    pub fn start(&'static self) {
        let memory = self.memory;
        memory.continuer.start();

        let options = DMNT_CHEAT_DEBUG_EVENTS.options();
        let thread = memory
            .debug_events_thread
            .create(&options, || self.handle_debug_events());
        let thread = expect_success(thread);
        memory.state.lock().debug_events_thread = Some(thread.handle());

        let options = DMNT_CHEAT_DETECT.options();
        let detect = memory
            .detect_thread
            .spawn(&options, || self.detect_launch());
        expect_success(detect);
        let options = DMNT_CHEAT_VIRTUAL_MACHINE.options();
        let machine = memory.machine_thread.spawn(&options, || self.run_cheats());
        expect_success(machine);
        thread.start();
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.memory.state.lock()
    }

    /// Returns the state if there is a process.
    #[doc(alias = "EnsureCheatProcess")]
    pub(crate) fn attached_state(&self) -> Result<MutexGuard<'_, State>> {
        let mut state = self.state();
        match self.has_process(&mut state) {
            true => Ok(state),
            false => Err(CHEAT_NOT_ATTACHED),
        }
    }

    /// Returns whether the debugger is attached to the current application, and leaves an old one.
    #[doc(alias = "HasActiveCheatProcess")]
    pub(crate) fn has_process(&self, state: &mut State) -> bool {
        let process = &state.process;
        let has_process = process.debug.is_some()
            && process_id(process.debug()).is_ok()
            && self
                .monitor
                .application_process_id()
                .is_ok_and(|id| id == process.metadata.process_id);
        if !has_process {
            self.close(state);
        }
        has_process
    }

    /// Leaves the process, which continues without cheats.
    #[doc(alias = "CloseActiveCheatProcess")]
    pub(crate) fn close(&self, state: &mut State) {
        let Some(debug) = state.process.debug.take() else {
            return;
        };
        state.process.is_paused = false;
        self.memory.resumed.signal();
        // The thread may wait for the handle.
        if let Some(thread) = state.debug_events_thread {
            expect_success(cancel_synchronization(thread));
        }
        drop(debug);

        if self.options.always_saves_toggles || state.saves_toggles {
            let program_id = state.process.metadata.program_id;
            state.cheats.save_toggles(program_id);
            state.saves_toggles = false;
        }
        state.process.metadata = CheatProcessMetadata::EMPTY;
        state.process.frozen.clear();
        state.cheats.clear();
        state.machine.reset_static_registers();
        state.needs_reload = true;

        self.process_event.signal();
    }

    /// Attaches to the current application. One that was just created waits for this.
    #[doc(alias = "AttachToApplicationProcess")]
    pub(crate) fn attach(&self, is_launch: bool) -> Result {
        let mut state = self.state();
        let state = &mut *state;
        if self.has_process(state) {
            if !is_launch {
                return Ok(());
            }
            self.close(state);
        }

        let process_id = check(self.monitor.application_process_id(), is_launch)?;
        state.process.metadata.process_id = process_id;
        let result = self.open(state, is_launch);
        if is_launch {
            expect_success(self.monitor.start_process(process_id));
        }
        match result {
            Ok(debug) => state.process.debug = Some(debug),
            Err(error) => {
                state.process.metadata.process_id = 0;
                return Err(error);
            }
        }
        state.process.is_paused = false;
        self.memory.resumed.signal();
        self.memory.attached.signal();
        self.process_event.signal();
        Ok(())
    }

    /// Loads the cheats for a process and debugs it. At its launch, that only happens if there are
    /// cheats and the user wants them.
    fn open(&self, state: &mut State, is_launch: bool) -> Result<OwnedHandle> {
        let metadata = &mut state.process.metadata;
        let details = check(self.monitor.process_info(metadata.process_id), is_launch)?;
        metadata.program_id = details.location.program_id;

        let process = details.handle.as_ref();
        let process = process.map_or(Handle::INVALID, OwnedHandle::raw);
        let region = |base, size| -> Result<MemoryRegionExtents> {
            Ok(MemoryRegionExtents {
                base: check(info(base, process, 0), is_launch)?,
                size: check(info(size, process, 0), is_launch)?,
            })
        };
        metadata.heap_extents = region(InfoType::HEAP_REGION_ADDRESS, InfoType::HEAP_REGION_SIZE)?;
        metadata.alias_extents =
            region(InfoType::ALIAS_REGION_ADDRESS, InfoType::ALIAS_REGION_SIZE)?;
        metadata.aslr_extents = region(InfoType::ASLR_REGION_ADDRESS, InfoType::ASLR_REGION_SIZE)?;
        if is_launch && !details.override_status.is_cheat_enabled() {
            return Err(CHEAT_NOT_ATTACHED);
        }

        // Every application has two modules at its start. The homebrew loader has one, and cheats
        // only run on it if the user asks for that.
        let mut modules = [ModuleInfo::default(); 2];
        let count = self
            .loader
            .process_modules(&mut modules, metadata.process_id);
        let main = match check(count, is_launch)? {
            2 => modules[1],
            1 if !is_launch => modules[0],
            _ => return Err(CHEAT_NOT_ATTACHED),
        };
        metadata.main_nso_extents = MemoryRegionExtents {
            base: main.address,
            size: main.size,
        };
        metadata.main_nso_module_id = main.module_id;

        let has_cheats = Self::load_cheats(state, self.options.enables_cheats);
        if is_launch && !has_cheats {
            return Err(CHEAT_NOT_ATTACHED);
        }
        check(
            debug_active_process(state.process.metadata.process_id),
            is_launch,
        )
    }

    /// Returns whether there is a file with cheats, and no file has a mistake.
    fn load_cheats(state: &mut State, is_enabled: bool) -> bool {
        let program_id = state.process.metadata.program_id;
        let module_id = state.process.metadata.main_nso_module_id;
        state.needs_reload = true;
        state.machine.reset_static_registers();
        let buffer = &mut state.buffer;
        if !state
            .cheats
            .load(program_id, &module_id, is_enabled, buffer)
        {
            return false;
        }
        let toggles = state.cheats.load_toggles(program_id, buffer);
        state.saves_toggles = toggles == Toggles::Loaded;
        toggles != Toggles::Invalid
    }

    #[doc(alias = "PauseCheatProcessUnsafe")]
    pub(crate) fn pause(&self, process: &mut Process) -> Result {
        process.is_paused = true;
        self.memory.resumed.clear();
        break_debug_process(process.debug())
    }

    #[doc(alias = "ResumeCheatProcessUnsafe")]
    pub(crate) fn resume(&self, process: &mut Process) {
        process.is_paused = false;
        self.memory.resumed.signal();
        let _ = self.memory.continuer.continue_process(process.debug());
    }

    #[doc(alias = "DetectLaunchThread")]
    fn detect_launch(&self) {
        loop {
            let hook = expect_success(self.monitor.hook_to_create_application_process());
            hook.wait();
            // Many applications have no cheats.
            let _ = self.attach(true);
        }
    }

    /// Lets the application continue whenever something happens in it.
    #[doc(alias = "DebugEventsThread")]
    fn handle_debug_events(&self) {
        loop {
            self.memory.attached.wait();
            loop {
                self.continue_process();
                // The wait also ends early after `close`, which can be about an older process.
                if self.attached_state().is_err() {
                    break;
                }
            }
        }
    }

    /// Continues the process until it ends or the wait for it is canceled.
    fn continue_process(&self) {
        loop {
            let debug = self.state().process.debug();
            if debug == Handle::INVALID || wait_synchronization_single(debug, i64::MAX).is_err() {
                return;
            }
            let mut state = self.state();
            if state.process.is_paused {
                drop(state);
                self.memory.resumed.wait();
            } else if self.has_process(&mut state) {
                match self
                    .memory
                    .continuer
                    .continue_process(state.process.debug())
                {
                    Err(error) if error == svc::PROCESS_TERMINATED => self.close(&mut state),
                    result => expect_success(result),
                }
            }
        }
    }

    #[doc(alias = "VirtualMachineThread")]
    fn run_cheats(&self) {
        loop {
            if let Ok(mut state) = self.attached_state() {
                self.run_once(&mut state);
            }
            sleep(TimeSpan::from_nanos(
                TimeSpan::from_secs(1).as_nanos() / RUNS_PER_SECOND,
            ));
        }
    }

    fn run_once(&self, state: &mut State) {
        if state.needs_reload {
            state.needs_reload = !state.machine.load(state.cheats.entries());
        }
        if !state.needs_reload && state.machine.program_size() != 0 {
            let keys_held = (self.keys_held)().unwrap_or(0);
            let metadata = state.process.metadata;
            let mut application = Application {
                manager: self,
                process: &mut state.process,
            };
            expect_success(state.machine.run(&metadata, keys_held, &mut application));
        }
        for FrozenAddressEntry { address, value } in state.process.frozen.entries() {
            let bytes = value.value.to_le_bytes();
            let _ = state
                .process
                .write(*address, &bytes[..usize::from(value.width)]);
        }
    }
}

/// The application for the cheats in the machine.
struct Application<'a> {
    manager: &'a CheatManager,
    process: &'a mut Process,
}

impl Environment for Application<'_> {
    fn read(&mut self, address: u64, buffer: &mut [u8]) -> Result {
        self.process.read(address, buffer)
    }

    fn write(&mut self, address: u64, data: &[u8]) -> Result {
        self.process.write(address, data)?;
        self.process
            .frozen
            .update(address, data.len(), |offset, bytes| {
                bytes.copy_from_slice(&data[offset..][..bytes.len()]);
            });
        Ok(())
    }

    fn pause(&mut self) {
        let _ = self.manager.pause(self.process);
    }

    fn resume(&mut self) {
        self.manager.resume(self.process);
    }

    #[doc(alias = "DebugLog")]
    fn log(&mut self, log_id: u32, value: u64) {
        const FOLDER: &str = "sdmc:/atmosphere/cheat_vm_logs";
        let _ = create_directory(FOLDER);
        // Only users who want the values create the file.
        let path = format!("{FOLDER}/{log_id:08x}.log");
        let Ok(file) = open_file(path, OpenMode::WRITE | OpenMode::ALLOW_APPEND) else {
            return;
        };
        if let Ok(end) = file.size() {
            let line = format!("{value:016x}\n");
            let _ = file.write(end, line.as_bytes(), WriteOption::FLUSH);
        }
    }
}
