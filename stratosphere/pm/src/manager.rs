// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use ams_boot2::{Launcher, launch_pre_sd_card_boot_programs_and_boot2};
use ams_fs::ContentAttributes;
use ams_ldr::{CreateProcessFlags, PinId, ProgramAttributes, ProgramInfo, ProgramInfoFlags};
use ams_ncm_types::{ContentMetaPlatform, ProgramId, ProgramLocation};
use ams_os::{
    ClearMode, Event, KernelEvent, MultiWaitHolder, Mutex, expect_success, target_firmware,
    wait_any,
};
use ams_pm::{LaunchFlags, ProcessEvent, ProcessEventInfo, ResourceLimitGroup, ResourceLimitValue};
use ams_results::{Result, pm};
use ams_sf::TargetFirmware;
use ams_sm::OverrideStatus;
use ams_svc::{Handle, LimitableResource, ProcessState};
use ams_svc_user::{OwnedHandle, reset_signal};

use crate::process::{Flags, Process, Processes};
use crate::resource_limits::ResourceLimits;
use crate::system::{Kernel, Services};

/// The attributes of all programs, because nobody says anything else yet.
#[doc(alias = "ProcessAttributes_Nx")]
const ATTRIBUTES: ProgramAttributes = ProgramAttributes {
    platform: ContentMetaPlatform::NX,
    content_attributes: ContentAttributes::empty(),
};

/// The programs that a debugger waits for.
struct Hooks {
    /// Invalid while there is no hook.
    program_id: ProgramId,
    application: bool,
}

/// The bits for [`ProcessManager::clear_hook`].
#[doc(alias = "HookType_ProgramId")]
const HOOK_PROGRAM_ID: u32 = 1 << 0;
#[doc(alias = "HookType_Application")]
const HOOK_APPLICATION: u32 = 1 << 1;

/// Starts and ends processes and knows what happens to them.
///
/// One thread has to call [`Self::run_tracker`].
pub struct ProcessManager<K, S> {
    kernel: K,
    services: S,
    limits: ResourceLimits,
    processes: Mutex<Processes>,
    hooks: Mutex<Hooks>,
    /// Signaled when there is another process to wait for.
    process_added: Event,
    has_boot_finished: AtomicBool,
    process_event: KernelEvent,
    hook_event: KernelEvent,
    application_hook_event: KernelEvent,
    boot_finished_event: KernelEvent,
}

impl<K, S> fmt::Debug for ProcessManager<K, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProcessManager").finish_non_exhaustive()
    }
}

fn is_since(version: TargetFirmware) -> bool {
    target_firmware() >= version
}

#[doc(alias = "GetLoaderCreateProcessParameterFlags")]
fn create_process_flags(flags: LaunchFlags) -> CreateProcessFlags {
    let mut create_flags = CreateProcessFlags::empty();
    let starts = is_since(TargetFirmware::V2_0_0) && !flags.contains(LaunchFlags::START_SUSPENDED);
    create_flags.set(
        CreateProcessFlags::ENABLE_JIT_DEBUG,
        starts || flags.contains(LaunchFlags::SIGNAL_ON_EXCEPTION),
    );
    create_flags.set(
        CreateProcessFlags::DISABLE_ASLR,
        flags.contains(LaunchFlags::DISABLE_ASLR),
    );
    create_flags
}

fn create_event() -> KernelEvent {
    expect_success(KernelEvent::create(ClearMode::Auto))
}

fn readable(event: &KernelEvent) -> Handle {
    event.readable().expect("this program created the event")
}

impl<K: Kernel, S: Services> ProcessManager<K, S> {
    /// Sets the resource limits. Aborts if the system has too few resources.
    #[doc(alias = "InitializeProcessManager")]
    pub fn new(kernel: K, services: S) -> Self {
        Self {
            limits: ResourceLimits::new(&kernel, &services),
            kernel,
            services,
            processes: Mutex::new(Processes::new()),
            hooks: Mutex::new(Hooks {
                program_id: ProgramId::INVALID,
                application: false,
            }),
            process_added: Event::new(false, ClearMode::Auto),
            has_boot_finished: AtomicBool::new(false),
            process_event: create_event(),
            hook_event: create_event(),
            application_hook_event: create_event(),
            boot_finished_event: create_event(),
        }
    }

    /// Returns whether the loader created a process for the program before.
    pub fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool> {
        self.services.has_launched_boot_program(program_id)
    }

    /// Starts a program and returns the ID of its process.
    pub fn launch_program(&self, location: ProgramLocation, flags: LaunchFlags) -> Result<u64> {
        let (info, override_status) = self
            .services
            .program_info_with_override(location, ATTRIBUTES)?;
        let is_application = info.flags.application_type() == ProgramInfoFlags::APPLICATION;
        if is_application && self.processes.lock().find_application().is_ok() {
            return Err(pm::APPLICATION_RUNNING);
        }

        // The loader can return another program.
        let location = ProgramLocation::new(info.program_id, location.storage_id);
        let pin_id = self.services.pin_program(location, override_status)?;
        let handle = self
            .create_process(pin_id, &info, override_status, flags)
            .inspect_err(|_| {
                let _ = self.services.unpin_program(pin_id);
            })?;

        let mut process = Process {
            id: expect_success(self.kernel.process_id(handle.raw())),
            handle: Some(handle),
            pin_id,
            location,
            override_status,
            state: ProcessState::CREATED,
            flags: Flags::empty(),
        };
        if let Err(error) = self.register_and_start(&mut process, &info, flags) {
            self.release(&mut process);
            return Err(error);
        }

        let id = process.id;
        self.processes.lock().add(process);
        self.process_added.signal();
        Ok(id)
    }

    fn create_process(
        &self,
        pin_id: PinId,
        info: &ProgramInfo,
        override_status: OverrideStatus,
        flags: LaunchFlags,
    ) -> Result<OwnedHandle> {
        let is_application = info.flags.application_type() == ProgramInfoFlags::APPLICATION;
        let boost = self.services.prepare_launch_program(
            info.program_id,
            override_status,
            is_application,
        )?;
        let set_boost = |size| {
            // An application also ends the boost for the last one.
            if boost > 0 || is_application {
                expect_success(self.limits.boost_system_memory_for_mitm(&self.kernel, size));
            }
        };
        set_boost(boost);

        self.limits.wait_available(&self.kernel, info);
        let limit = self.limits.handle(info);
        self.services
            .create_process(pin_id, create_process_flags(flags), limit, ATTRIBUTES)
            .inspect_err(|_| set_boost(0))
    }

    fn register_and_start(
        &self,
        process: &mut Process,
        info: &ProgramInfo,
        flags: LaunchFlags,
    ) -> Result {
        let access = info.split_access_control();
        let access = access.expect("the loader checks the access control data");
        self.services.register_program(
            process.id,
            process.location,
            access.aci_fah,
            access.acid_fac,
        )?;
        self.services.register_process(
            process.id,
            process.location.program_id,
            process.override_status,
            access.acid_sac,
            access.aci_sac,
        )?;

        let is_application = info.flags.application_type() == ProgramInfoFlags::APPLICATION;
        let can_debug =
            info.flags.contains(ProgramInfoFlags::ALLOW_DEBUG) || !is_since(TargetFirmware::V2_0_0);
        process.flags.set(Flags::APPLICATION, is_application);
        process.flags.set(
            Flags::SIGNAL_ON_START,
            is_since(TargetFirmware::V2_0_0)
                && flags.contains(LaunchFlags::SIGNAL_ON_START)
                && can_debug,
        );
        process.flags.set(
            Flags::SIGNAL_ON_EXIT,
            flags.contains(LaunchFlags::SIGNAL_ON_EXIT),
        );
        process.flags.set(
            Flags::SIGNAL_ON_DEBUG_EVENT,
            flags.contains(LaunchFlags::SIGNAL_ON_DEBUG_EVENT) && can_debug,
        );

        // A debugger that waits for the program starts it.
        let mut hooks = self.hooks.lock();
        if process.location.program_id == hooks.program_id {
            hooks.program_id = ProgramId::INVALID;
            self.hook_event.signal();
        } else if is_application && hooks.application {
            hooks.application = false;
            self.application_hook_event.signal();
        } else if !flags.contains(LaunchFlags::START_SUSPENDED) {
            drop(hooks);
            self.start(process, info)?;
        }
        Ok(())
    }

    fn start(&self, process: &mut Process, info: &ProgramInfo) -> Result {
        self.kernel.start_process(
            process.handle(),
            info.main_thread_priority.into(),
            info.default_cpu_id.into(),
            info.main_thread_stack_size,
        )?;
        process.state = ProcessState::RUNNING;
        Ok(())
    }

    /// Makes the other programs forget a process, and closes its handle.
    #[doc(alias = "Cleanup")]
    fn release(&self, process: &mut Process) {
        let Some(handle) = process.handle.take() else {
            return;
        };
        // There is nothing to do if one of them does not know the process.
        let _ = self.services.unregister_program(process.id);
        let _ = self.services.unregister_process(process.id);
        let _ = self.services.unpin_program(process.pin_id);
        drop(handle);
    }

    /// Starts a process that was created suspended or that a hook stopped.
    pub fn start_process(&self, id: u64) -> Result {
        let mut processes = self.processes.lock();
        let process = processes.find(id)?;
        if process.has_started() {
            return Err(pm::ALREADY_STARTED);
        }
        let info = self.services.program_info(process.location, ATTRIBUTES)?;
        self.start(process, &info)
    }

    pub fn terminate_process(&self, id: u64) -> Result {
        let mut processes = self.processes.lock();
        let process = processes.find(id)?;
        self.kernel.terminate_process(process.handle())
    }

    pub fn terminate_program(&self, program_id: ProgramId) -> Result {
        let mut processes = self.processes.lock();
        let process = processes.find_program(program_id)?;
        self.kernel.terminate_process(process.handle())
    }

    /// Returns the event that is signaled when [`Self::process_event_info`] has news.
    #[doc(alias = "GetProcessEventHandle")]
    pub fn process_event(&self) -> Handle {
        readable(&self.process_event)
    }

    /// Returns the next thing that happened to a process and forgets it.
    #[doc(alias = "GetProcessEventInfo")]
    pub fn process_event_info(&self) -> ProcessEventInfo {
        let mut processes = self.processes.lock();
        for process in &mut processes.living {
            let event = if process.has_started() && process.take_flag(Flags::STARTED_STATE_CHANGED)
            {
                ProcessEvent::STARTED
            } else if process.take_flag(Flags::SUSPENDED_STATE_CHANGED) {
                match process.flags.contains(Flags::SUSPENDED) {
                    true => ProcessEvent::DEBUG_BREAK,
                    false => ProcessEvent::DEBUG_RUNNING,
                }
            } else if process.take_flag(Flags::EXCEPTION_OCCURRED) {
                ProcessEvent::EXCEPTION
            } else if !is_since(TargetFirmware::V5_0_0)
                && process.flags.contains(Flags::SIGNAL_ON_EXIT)
                && process.state == ProcessState::TERMINATED
            {
                ProcessEvent::EXITED
            } else {
                continue;
            };
            return ProcessEventInfo::new(event, process.id);
        }
        match processes.exited.pop_front() {
            Some(id) => ProcessEventInfo::new(ProcessEvent::EXITED, id),
            None => ProcessEventInfo::new(ProcessEvent::NONE, 0),
        }
    }

    /// Forgets a process that ended. Only needed before 5.0.0.
    pub fn cleanup_process(&self, id: u64) -> Result {
        let mut processes = self.processes.lock();
        if processes.find(id)?.state != ProcessState::TERMINATED {
            return Err(pm::NOT_TERMINATED);
        }
        processes.remove(id);
        Ok(())
    }

    pub fn clear_exception_occurred(&self, id: u64) -> Result {
        let mut processes = self.processes.lock();
        processes.find(id)?.flags.remove(Flags::EXCEPTION_OCCURRED);
        Ok(())
    }

    /// Passes the processes with an exception that no debugger looked at yet, up to `count`.
    /// Returns their number.
    #[doc(alias = "GetExceptionProcessIdList")]
    pub fn processes_with_exception(&self, count: usize, mut f: impl FnMut(usize, u64)) -> usize {
        let processes = self.processes.lock();
        processes
            .living
            .iter()
            .filter(|process| process.flags.contains(Flags::EXCEPTION_WAITING_ATTACH))
            .take(count)
            .enumerate()
            .map(|(index, process)| f(index, process.id))
            .count()
    }

    pub fn process_id(&self, program_id: ProgramId) -> Result<u64> {
        let mut processes = self.processes.lock();
        Ok(processes.find_program(program_id)?.id)
    }

    pub fn program_id(&self, id: u64) -> Result<ProgramId> {
        let mut processes = self.processes.lock();
        Ok(processes.find(id)?.location.program_id)
    }

    pub fn application_process_id(&self) -> Result<u64> {
        Ok(self.processes.lock().find_application()?.id)
    }

    /// Returns the handle of a process, which is invalid after its end, and what it runs.
    #[doc(alias = "AtmosphereGetProcessInfo")]
    pub fn process_info(&self, id: u64) -> Result<(Handle, ProgramLocation, OverrideStatus)> {
        let mut processes = self.processes.lock();
        let process = processes.find(id)?;
        Ok((process.handle(), process.location, process.override_status))
    }

    /// Keeps the next process of a program from starting, and returns the event for it.
    pub fn hook_to_create_process(&self, program_id: ProgramId) -> Result<Handle> {
        let mut hooks = self.hooks.lock();
        if hooks.program_id != ProgramId::INVALID {
            return Err(pm::DEBUG_HOOK_IN_USE);
        }
        hooks.program_id = program_id;
        Ok(readable(&self.hook_event))
    }

    /// Keeps the next application from starting, and returns the event for it.
    pub fn hook_to_create_application_process(&self) -> Result<Handle> {
        let mut hooks = self.hooks.lock();
        if hooks.application {
            return Err(pm::DEBUG_HOOK_IN_USE);
        }
        hooks.application = true;
        Ok(readable(&self.application_hook_event))
    }

    pub fn clear_hook(&self, which: u32) {
        let mut hooks = self.hooks.lock();
        if which & HOOK_PROGRAM_ID != 0 {
            hooks.program_id = ProgramId::INVALID;
        }
        if which & HOOK_APPLICATION != 0 {
            hooks.application = false;
        }
    }

    /// Starts the programs that wait for the end of the startup. Later calls do nothing.
    pub fn notify_boot_finished(&self) {
        if self.has_boot_finished.load(Relaxed) {
            return;
        }
        // Newer versions of this program do not ask the secure monitor anything.
        if !is_since(TargetFirmware::V23_0_0) && self.services.is_program_verification_disabled() {
            // The original does not check this either.
            let _ = self.services.disable_program_verification();
        }
        launch_pre_sd_card_boot_programs_and_boot2(self, &self.services);
        self.has_boot_finished.store(true, Relaxed);
        self.boot_finished_event.signal();
    }

    /// Returns the event for the end of the startup.
    ///
    /// # Panics
    ///
    /// Panics outside of the recovery mode, as the original does.
    #[doc(alias = "GetBootFinishedEventHandle")]
    pub fn boot_finished_event(&self) -> Handle {
        assert!(self.services.is_recovery_boot(), "not in recovery mode");
        readable(&self.boot_finished_event)
    }

    pub fn boost_system_memory_resource_limit(&self, size: u64) -> Result {
        self.limits.boost_system_memory(&self.kernel, size)
    }

    pub fn boost_application_thread_resource_limit(&self) -> Result {
        self.limits.boost_application_threads(&self.kernel)
    }

    pub fn boost_system_thread_resource_limit(&self) -> Result {
        self.limits.boost_system_threads(&self.kernel)
    }

    pub fn applet_resource_limit_current_value(&self) -> ResourceLimitValue {
        self.limits
            .current(&self.kernel, ResourceLimitGroup::APPLET)
    }

    pub fn applet_resource_limit_peak_value(&self) -> ResourceLimitValue {
        self.limits.peak(&self.kernel, ResourceLimitGroup::APPLET)
    }

    /// Returns how much a group uses of a resource, and its limit.
    pub fn current_limit_info(
        &self,
        group: ResourceLimitGroup,
        resource: LimitableResource,
    ) -> Result<(i64, i64)> {
        self.limits.usage(&self.kernel, group, resource)
    }

    /// Waits for changes of all processes. Never returns.
    #[doc(alias = "ProcessTracker")]
    pub fn run_tracker(&self) -> ! {
        loop {
            self.track();
        }
    }

    fn track(&self) {
        let (ids, mut holders) = {
            let processes = self.processes.lock();
            let count = processes.living.len();
            let (mut ids, mut holders) = (Vec::with_capacity(count), Vec::with_capacity(count + 1));
            for process in &processes.living {
                if let Some(handle) = &process.handle {
                    ids.push(process.id);
                    holders.push(MultiWaitHolder::for_handle(handle.raw()));
                }
            }
            (ids, holders)
        };
        holders.push(MultiWaitHolder::from(&self.process_added));

        match ids.get(wait_any(&mut holders)) {
            Some(id) => self.on_process_signaled(*id),
            None => self.process_added.clear(),
        }
    }

    fn on_process_signaled(&self, id: u64) {
        let mut processes = self.processes.lock();
        let Ok(process) = processes.find(id) else {
            return;
        };

        // The signal can be gone already.
        let _ = reset_signal(process.handle());
        let old_state = process.state;
        process.state = expect_success(self.kernel.process_state(process.handle()));
        if old_state == ProcessState::CRASHED && process.state != ProcessState::CRASHED {
            process.flags.remove(Flags::EXCEPTION_WAITING_ATTACH);
        }

        let signals_debug_events = process.flags.contains(Flags::SIGNAL_ON_DEBUG_EVENT);
        match process.state {
            ProcessState::RUNNING | ProcessState::RUNNING_ATTACHED => {
                if signals_debug_events {
                    process.flags.remove(Flags::SUSPENDED);
                    process.flags.insert(Flags::SUSPENDED_STATE_CHANGED);
                    self.process_event.signal();
                } else if process.state == ProcessState::RUNNING
                    && process.take_flag(Flags::SIGNAL_ON_START)
                {
                    process.flags.insert(Flags::STARTED_STATE_CHANGED);
                    self.process_event.signal();
                }
                process.flags.remove(Flags::UNHANDLED_EXCEPTION);
            }
            ProcessState::CRASHED => {
                if !process.flags.contains(Flags::UNHANDLED_EXCEPTION) {
                    process
                        .flags
                        .insert(Flags::EXCEPTION_OCCURRED | Flags::UNHANDLED_EXCEPTION);
                    self.process_event.signal();
                }
                process.flags.insert(Flags::EXCEPTION_WAITING_ATTACH);
            }
            ProcessState::DEBUG_BREAK if signals_debug_events => {
                process
                    .flags
                    .insert(Flags::SUSPENDED | Flags::SUSPENDED_STATE_CHANGED);
                self.process_event.signal();
            }
            ProcessState::TERMINATED => {
                self.release(process);
                let signals = process.flags.contains(Flags::SIGNAL_ON_EXIT);
                if is_since(TargetFirmware::V5_0_0) {
                    if signals {
                        processes.exited.push_back(id);
                    }
                    processes.remove(id);
                } else if !signals {
                    processes.remove(id);
                }
                if signals {
                    self.process_event.signal();
                }
            }
            _ => {}
        }
    }
}

impl<K: Kernel, S: Services> Launcher for ProcessManager<K, S> {
    fn launch_program(&self, location: ProgramLocation, flags: LaunchFlags) -> Result<u64> {
        Self::launch_program(self, location, flags)
    }
}
