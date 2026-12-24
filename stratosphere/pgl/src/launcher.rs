// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::format;

use ams_ncm_types::{ProgramId, ProgramLocation, StorageId, SystemDebugAppletId, SystemProgramId};
use ams_os::{Mutex, expect_success};
use ams_pgl::{LaunchFlags, ProgramLaunchProperty, SnapShotDumpType};
use ams_pm::{ProcessEvent, ProcessEventInfo};
use ams_results::{Result, pgl};

use crate::observer::{Observers, Subscription};
use crate::package::HostPackage;
use crate::system::{Setting, System};

#[doc(alias = "ProcessDataCount")]
const MAX_PROCESSES: usize = 0x20;

/// The most bytes that the program for snapshots gets, with the zero at the end.
pub const MAX_SNAP_SHOT_ARGUMENT: usize = 800;

/// A process that the launcher started and that did not end yet.
#[doc(alias("ProcessData", "ProcessDataFlag"))]
#[derive(Debug)]
struct Process {
    id: u64,
    allows_detailed_report: bool,
    enables_detailed_report: bool,
    allows_screen_shot: bool,
    /// Nothing means that the setting decides.
    outputs_all_log: Option<bool>,
}

/// The programs that look at a crash.
#[derive(Clone, Copy, Debug, Default)]
struct CrashReport {
    #[doc(alias = "g_crashed_process_id")]
    crashed: Option<u64>,
    #[doc(alias = "g_creport_process_id")]
    reporter: Option<u64>,
    #[doc(alias = "g_ssd_process_id")]
    snap_shot_dumper: Option<u64>,
}

/// Starts programs and handles what happens to them.
#[derive(Debug)]
pub struct Launcher<S> {
    system: S,
    enables_jit_debug: bool,
    enables_screen_shot: bool,
    is_production: bool,
    processes: Mutex<[Option<Process>; MAX_PROCESSES]>,
    crash_report: Mutex<CrashReport>,
    observers: Observers,
}

fn find(processes: &mut [Option<Process>], id: u64) -> Option<&mut Process> {
    processes
        .iter_mut()
        .flatten()
        .find(|process| process.id == id)
}

impl<S: System> Launcher<S> {
    /// Gives programs more threads if the settings say so, and reads all other settings that do
    /// not change.
    #[doc(alias("StartServer", "InitializeProcessControlTask"))]
    pub fn new(system: S) -> Self {
        // The original does not check either whether this works.
        if system.setting(Setting::ApplicationExtraThread) == Some(true) {
            let _ = system.boost_application_thread_resource_limit();
        }
        if system.setting(Setting::SystemExtraThread) == Some(true) {
            let _ = system.boost_system_thread_resource_limit();
        }
        Self {
            enables_jit_debug: system.setting(Setting::JitDebug).unwrap_or(false),
            enables_screen_shot: system.setting(Setting::CrashScreenShot).unwrap_or(true),
            is_production: !system.is_debug_mode_enabled(),
            system,
            processes: Mutex::new([const { None }; MAX_PROCESSES]),
            crash_report: Mutex::new(CrashReport::default()),
            observers: Observers::new(),
        }
    }

    pub(crate) fn system(&self) -> &S {
        &self.system
    }

    #[doc(alias = "ConvertToProcessDataFlags")]
    fn new_process(&self, id: u64, flags: LaunchFlags) -> Process {
        let is_detailed = flags.contains(LaunchFlags::ENABLE_DETAILED_CRASH_REPORT);
        let screen_shot = match self.is_production {
            true => LaunchFlags::ENABLE_CRASH_REPORT_SCREEN_SHOT_FOR_PRODUCTION,
            false => LaunchFlags::ENABLE_CRASH_REPORT_SCREEN_SHOT_FOR_DEVELOP,
        };
        Process {
            id,
            allows_detailed_report: is_detailed,
            enables_detailed_report: is_detailed,
            allows_screen_shot: is_detailed
                && self.enables_screen_shot
                && flags.contains(screen_shot),
            outputs_all_log: None,
        }
    }

    /// Starts a program. `process_flags` are the bits of [`ams_pm::LaunchFlags`].
    ///
    /// # Panics
    ///
    /// Panics if there are too many processes.
    pub fn launch_program(
        &self,
        location: ProgramLocation,
        process_flags: u32,
        flags: LaunchFlags,
    ) -> Result<u64> {
        let mut process_flags = ams_pm::LaunchFlags::from_value(process_flags);
        if self.enables_jit_debug {
            process_flags |= ams_pm::LaunchFlags::SIGNAL_ON_EXCEPTION;
        }

        // The first event of the process has to wait until the process is in the list.
        let mut processes = self.processes.lock();
        let id = self.system.launch_program(location, process_flags)?;
        let free = processes.iter_mut().find(|process| process.is_none());
        *free.expect("too many processes") = Some(self.new_process(id, flags));
        Ok(id)
    }

    /// Starts a program from a package on a computer.
    pub fn launch_program_from_host(&self, package: &[u8], process_flags: u32) -> Result<u64> {
        let package = HostPackage::open(&self.system, package)?;
        let property = package.program()?;
        let resolver = self.system.open_host_resolver()?;
        let path = package.program_path(property.id_offset)?;
        let program_id = ProgramId(property.id);
        self.system
            .redirect_host_program(&resolver, program_id, &path)?;
        let location = ProgramLocation::new(program_id, StorageId::HOST);
        self.launch_program(location, process_flags, LaunchFlags::empty())
    }

    #[doc(alias = "GetProgramLaunchPropertyFromHost")]
    pub fn host_program_launch_property(&self, package: &[u8]) -> Result<ProgramLaunchProperty> {
        HostPackage::open(&self.system, package)?.program()
    }

    #[doc(alias = "GetRunningApplicationProcessId")]
    pub fn running_application_process_id(&self) -> Result<u64> {
        let id = self.system.application_process_id();
        id.map_err(|_| pgl::APPLICATION_NOT_RUNNING)
    }

    pub fn is_running_process(&self, process_id: u64) -> bool {
        self.with_process(process_id, |_| ()).is_some()
    }

    fn with_process<R>(&self, id: u64, f: impl FnOnce(&mut Process) -> R) -> Option<R> {
        find(&mut *self.processes.lock(), id).map(f)
    }

    /// Returns nothing when no application runs or when something else started it.
    fn with_application<R>(&self, f: impl FnOnce(&mut Process) -> R) -> Option<R> {
        let id = self.system.application_process_id().ok()?;
        self.with_process(id, f)
    }

    pub fn enable_application_crash_report(&self, is_enabled: bool) {
        self.with_application(|process| process.enables_detailed_report = is_enabled);
    }

    #[doc(alias = "EnableApplicationCrashReport2")]
    pub fn enable_process_crash_report(&self, process_id: u64, is_enabled: bool) {
        self.with_process(process_id, |process| {
            process.enables_detailed_report = is_enabled;
        });
    }

    pub fn is_application_crash_report_enabled(&self) -> bool {
        self.with_application(|process| process.enables_detailed_report)
            .unwrap_or(false)
    }

    pub fn enable_application_all_thread_dump_on_crash(&self, is_enabled: bool) {
        self.with_application(|process| process.outputs_all_log = Some(is_enabled));
    }

    /// Lets a program save the state of the application.
    pub fn trigger_snap_shot_dumper(&self, dump_type: SnapShotDumpType, argument: &[u8]) -> Result {
        let process_id = self.system.application_process_id()?;
        let result = self.dump_snap_shot(process_id, dump_type, Some(argument));
        // The end of the dumper only leads to a report when a crash started it.
        self.crash_report.lock().snap_shot_dumper = None;
        result
    }

    #[doc(alias = "CreateShellEvent")]
    pub(crate) fn subscribe(&self) -> Result<Subscription> {
        self.observers.subscribe()
    }

    /// Handles everything that happens to processes. A thread has to do this all the time.
    #[doc(alias = "ProcessControlTask")]
    pub fn watch_processes(&self) -> ! {
        let event = expect_success(self.system.process_event());
        loop {
            event.wait();
            event.clear();
            self.handle_events();
        }
    }

    pub(crate) fn handle_events(&self) {
        while let Ok(info) = self.system.process_event_info() {
            match info.process_event() {
                Some(ProcessEvent::NONE) => break,
                Some(ProcessEvent::EXITED) => {
                    let crash_report = *self.crash_report.lock();
                    if crash_report.snap_shot_dumper == Some(info.process_id)
                        && let Some(crashed) = crash_report.crashed
                    {
                        self.report_crash(crashed);
                    }
                    self.handle_event(info);
                }
                Some(
                    ProcessEvent::STARTED
                    | ProcessEvent::EXCEPTION
                    | ProcessEvent::DEBUG_RUNNING
                    | ProcessEvent::DEBUG_BREAK,
                ) => self.handle_event(info),
                _ => panic!("unknown event of a process: {info:?}"),
            }
        }
    }

    #[doc(alias = "OnProcessEvent")]
    fn handle_event(&self, info: ProcessEventInfo) {
        let is_ours = {
            let mut processes = self.processes.lock();
            let process = processes
                .iter_mut()
                .find(|process| matches!(process, Some(process) if process.id == info.process_id));
            let is_ours = process.is_some();
            if let Some(process) = process
                && info.process_event() == Some(ProcessEvent::EXITED)
            {
                *process = None;
            }
            is_ours
        };
        if is_ours {
            self.observers.notify(info);
        }
        if info.process_event() == Some(ProcessEvent::EXCEPTION) {
            self.handle_exception(info.process_id);
        }
    }

    fn handle_exception(&self, process_id: u64) {
        if !self.enables_jit_debug {
            self.report_crash(process_id);
        } else if self.is_running_process(process_id) {
            let _ = self.dump_snap_shot(process_id, self.snap_shot_dump_type(), None);
        } else {
            let _ = self.system.terminate_process(process_id);
        }
    }

    #[doc(alias = "GetSnapShotDumpType")]
    fn snap_shot_dump_type(&self) -> SnapShotDumpType {
        let is_set = |setting| self.system.setting(setting) == Some(true);
        match is_set(Setting::AutoDump) {
            false => SnapShotDumpType::NONE,
            true if is_set(Setting::FullDump) => SnapShotDumpType::FULL,
            true => SnapShotDumpType::AUTO,
        }
    }

    #[doc(alias = "TriggerSnapShotDumper")]
    fn dump_snap_shot(
        &self,
        process_id: u64,
        dump_type: SnapShotDumpType,
        argument: Option<&[u8]>,
    ) -> Result {
        let dump = match dump_type {
            SnapShotDumpType::NONE => -1,
            SnapShotDumpType::AUTO => 0,
            SnapShotDumpType::FULL => 1,
            _ => return Err(pgl::NOT_IMPLEMENTED),
        };
        let outputs_all_log = self
            .with_process(process_id, |process| process.outputs_all_log)
            .flatten()
            .unwrap_or_else(|| self.system.setting(Setting::OutputAllLog) == Some(true));

        let mut arguments = format!("D {process_id:010}").into_bytes();
        if let Some(argument) = argument {
            arguments.extend_from_slice(b" \"");
            arguments.extend(argument.iter().take_while(|byte| **byte != 0));
            arguments.push(b'"');
        }
        let options = format!(" -log {} -dump {dump}", i32::from(outputs_all_log));
        arguments.extend_from_slice(options.as_bytes());
        arguments.truncate(MAX_SNAP_SHOT_ARGUMENT - 1);
        arguments.push(0);

        let dumper = ProgramId::from(SystemDebugAppletId::SNAP_SHOT_DUMPER);
        let dumper_process = self.start_helper(dumper, &arguments)?;
        let mut crash_report = self.crash_report.lock();
        crash_report.crashed = Some(process_id);
        crash_report.snap_shot_dumper = Some(dumper_process);
        Ok(())
    }

    /// Starts the program that writes a report about a process, or ends both when it is that
    /// program that crashed.
    #[doc(alias = "TriggerCrashReport")]
    fn report_crash(&self, process_id: u64) {
        {
            let mut crash_report = self.crash_report.lock();
            if crash_report.reporter == Some(process_id) {
                let crashed = crash_report.crashed.take();
                crash_report.reporter = None;
                drop(crash_report);
                for id in crashed.into_iter().chain([process_id]) {
                    let _ = self.system.terminate_process(id);
                }
                return;
            }
        }

        let (is_detailed, allows_screen_shot) = self
            .with_process(process_id, |process| {
                let is_detailed = process.allows_detailed_report && process.enables_detailed_report;
                (is_detailed, process.allows_screen_shot)
            })
            .unwrap_or_default();
        let has_screen_shot = self.system.may_share_error_reports() && allows_screen_shot;
        let arguments = format!(
            "{} {} {} {}\0",
            process_id.cast_signed(),
            i32::from(is_detailed),
            i32::from(has_screen_shot),
            i32::from(self.enables_jit_debug),
        );
        if let Ok(reporter) =
            self.start_helper(SystemProgramId::CREPORT.into(), arguments.as_bytes())
        {
            let mut crash_report = self.crash_report.lock();
            crash_report.crashed = Some(process_id);
            crash_report.reporter = Some(reporter);
        }
    }

    /// Starts a program of the system that is not in the list of processes.
    fn start_helper(&self, program_id: ProgramId, arguments: &[u8]) -> Result<u64> {
        self.system.set_program_argument(program_id, arguments)?;
        let location = ProgramLocation::new(program_id, StorageId::BUILT_IN_SYSTEM);
        self.system
            .launch_program(location, ams_pm::LaunchFlags::empty())
    }
}
