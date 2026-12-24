// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::boxed::Box;
use std::collections::HashMap;
use std::format;
use std::ops::RangeInclusive;
use std::string::String;
use std::sync::{Arc, Mutex, MutexGuard};
use std::vec::Vec;

use ams_boot2::PreSdCardSystem;
use ams_ldr::{CreateProcessFlags, PinId, ProgramAttributes, ProgramInfo, ProgramInfoFlags};
use ams_ncm_types::{ProgramId, ProgramLocation, StorageId};
use ams_os::set_target_firmware;
use ams_os::thread::{ThreadOptions, ThreadStorage, sleep};
use ams_results::{Error, Result, ncm, svc};
use ams_sf::TargetFirmware;
use ams_sm::{OverrideFlags, OverrideStatus, ServiceName};
use ams_spl::{MemoryArrangement, SocType};
use ams_svc::{Handle, LimitableResource, PhysicalMemorySystemInfo, ProcessState};
use ams_svc_user::{OwnedHandle, create_event, signal_event, simulation};
use ams_util::TimeSpan;
use bytemuck::Zeroable;

use crate::{Kernel, ProcessManager, Registry, Services};

pub const MB: u64 = 1 << 20;
/// The resource limit of the system.
const SYSTEM_LIMIT: Handle = Handle(0x100);

struct Process {
    id: u64,
    handle: Handle,
    signal: OwnedHandle,
    state: ProcessState,
}

#[derive(Default)]
struct State {
    log: Vec<String>,
    programs: HashMap<ProgramId, ProgramInfo>,
    processes: Vec<Process>,
    /// The resource limits for applications and applets.
    limit_handles: Vec<Handle>,
    /// The commands that fail.
    failures: HashMap<&'static str, Error>,
    limits: [[u64; 5]; 3],
    /// What the resource limits count, for the next questions about it.
    usage: Vec<i64>,
    used_application_memory: Vec<u64>,
    mitm_memory: u64,
    is_verification_disabled: bool,
    is_recovery_boot: bool,
}

/// The kernel and the other programs. Clones are the same console.
#[derive(Clone, Default)]
pub struct Console(Arc<Mutex<State>>);

pub type Manager = ProcessManager<Console, Console>;

impl Console {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn log(&self, entry: String) {
        self.state().log.push(entry);
    }

    /// Writes a command down, which the test can let fail.
    fn call(&self, name: &'static str, arguments: String) -> Result {
        let mut state = self.state();
        state.log.push(format!("{name}{arguments}"));
        state.failures.get(name).map_or(Ok(()), |error| Err(*error))
    }

    pub fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.state().log)
    }

    pub fn fail(&self, name: &'static str) {
        self.state().failures.insert(name, svc::LIMIT_REACHED);
    }

    pub fn succeed(&self) {
        self.state().failures.clear();
    }

    pub fn add_program(&self, id: u64, flags: ProgramInfoFlags) -> ProgramLocation {
        let mut info = ProgramInfo::zeroed();
        info.program_id = ProgramId(id);
        info.flags = flags;
        info.main_thread_priority = 44;
        info.default_cpu_id = 3;
        info.main_thread_stack_size = 0x4000;
        (info.acid_sac_size, info.aci_sac_size) = (1, 2);
        (info.acid_fac_size, info.aci_fah_size) = (3, 4);
        info.access_control[..10].copy_from_slice(&[1, 2, 2, 3, 3, 3, 4, 4, 4, 4]);
        self.state().programs.insert(ProgramId(id), info);
        ProgramLocation::new(ProgramId(id), StorageId::BUILT_IN_SYSTEM)
    }

    /// Lets something happen to a process and waits until the process manager knows it.
    pub fn change(&self, id: u64, new_state: ProcessState) {
        self.change_if(|process| process.id == id, new_state)
            .unwrap();
        settle();
    }

    fn change_if(&self, f: impl Fn(&Process) -> bool, new_state: ProcessState) -> Result {
        let signal = {
            let mut state = self.state();
            let process = state.processes.iter_mut().find(|process| f(process));
            let process = process.ok_or(svc::INVALID_HANDLE)?;
            process.state = new_state;
            process.signal.raw()
        };
        signal_event(signal)
    }

    pub fn limit(&self, group: usize, resource: usize) -> u64 {
        self.state().limits[group][resource]
    }

    pub fn set_usage(&self, usage: &[i64], used_application_memory: &[u64]) {
        let mut state = self.state();
        state.usage = usage.to_vec();
        state.used_application_memory = used_application_memory.to_vec();
    }

    pub fn set_mitm_memory(&self, size: u64) {
        self.state().mitm_memory = size;
    }

    pub fn set_boot_mode(&self, is_verification_disabled: bool, is_recovery_boot: bool) {
        let mut state = self.state();
        state.is_verification_disabled = is_verification_disabled;
        state.is_recovery_boot = is_recovery_boot;
    }

    /// Returns the group of a resource limit.
    fn index(&self, limit: Handle) -> usize {
        let state = self.state();
        let mut limits = [SYSTEM_LIMIT].iter().chain(&state.limit_handles);
        limits.position(|other| *other == limit).unwrap()
    }

    fn info(&self, id: ProgramId) -> Result<ProgramInfo> {
        let state = self.state();
        let info = state.programs.get(&id).copied();
        info.ok_or(ncm::CONTENT_META_NOT_FOUND)
    }
}

/// Waits until the other thread has nothing to do.
pub fn settle() {
    sleep(TimeSpan::from_millis(1));
}

/// Runs a test with a process manager on a simulated console, with different orders of threads.
pub fn with_console(firmware: TargetFirmware, mut test: impl FnMut(&Console, &'static Manager)) {
    simulation::run(|| run(firmware, &mut test));
    for seed in 0..20 {
        simulation::run_shuffled(seed, || run(firmware, &mut test));
    }
}

fn run(firmware: TargetFirmware, test: &mut impl FnMut(&Console, &'static Manager)) {
    set_target_firmware(firmware);
    let console = Console::default();
    let system = [4 * 1024 * MB, 1536, 700, 200, 900];
    console.state().limits[0] = system;
    let manager = ProcessManager::new(console.clone(), console.clone());
    let manager: &'static Manager = Box::leak(Box::new(manager));

    let storage: &ThreadStorage<0x8000> = Box::leak(Box::new(ThreadStorage::new()));
    storage
        .spawn(&ThreadOptions::new("tracker", 21), || manager.run_tracker())
        .unwrap();
    test(&console, manager);
}

fn next<T: Copy + Default>(values: &mut Vec<T>) -> T {
    match values.is_empty() {
        true => T::default(),
        false => values.remove(0),
    }
}

impl Kernel for Console {
    fn initial_process_ids(&self) -> Result<RangeInclusive<u64>> {
        Ok(1..=simulation::PROCESS_ID)
    }

    fn process_ids(&self, ids: &mut [u64]) -> Result<usize> {
        ids[..3].copy_from_slice(&[7, simulation::PROCESS_ID, 0x80]);
        Ok(3)
    }

    fn program_id(&self, process_id: u64) -> Result<ProgramId> {
        Ok(ProgramId(process_id << 8))
    }

    fn process_id(&self, process: Handle) -> Result<u64> {
        let state = self.state();
        let mut processes = state.processes.iter();
        let process = processes.find(|other| other.handle == process);
        Ok(process.ok_or(svc::INVALID_HANDLE)?.id)
    }

    fn process_state(&self, process: Handle) -> Result<ProcessState> {
        let state = self.state();
        let mut processes = state.processes.iter();
        let process = processes.find(|other| other.handle == process);
        Ok(process.ok_or(svc::INVALID_HANDLE)?.state)
    }

    fn start_process(&self, process: Handle, priority: i32, core: i32, stack_size: u32) -> Result {
        self.call("start", format!(" {priority} {core} {stack_size:#x}"))?;
        self.change_if(|other| other.handle == process, ProcessState::RUNNING)
    }

    fn terminate_process(&self, process: Handle) -> Result {
        self.call("terminate", String::new())?;
        self.change_if(|other| other.handle == process, ProcessState::TERMINATED)
    }

    fn system_resource_limit(&self) -> Result<Handle> {
        Ok(SYSTEM_LIMIT)
    }

    fn create_resource_limit(&self) -> Result<OwnedHandle> {
        // The simulation has no resource limits, but any handle will do.
        let (_, limit) = create_event()?;
        self.state().limit_handles.push(limit.raw());
        Ok(limit)
    }

    fn limit_value(&self, limit: Handle, resource: LimitableResource) -> Result<i64> {
        let group = self.index(limit);
        Ok(self.state().limits[group][resource.0 as usize] as i64)
    }

    fn current_value(&self, _limit: Handle, _resource: LimitableResource) -> Result<i64> {
        Ok(next(&mut self.state().usage))
    }

    fn peak_value(&self, limit: Handle, resource: LimitableResource) -> Result<i64> {
        Ok(self.index(limit) as i64 * 0x10 + i64::from(resource.0))
    }

    fn set_limit_value(&self, limit: Handle, resource: LimitableResource, value: u64) -> Result {
        let (group, resource) = (self.index(limit), resource.0 as usize);
        let name = ["system limit", "application limit", "applet limit"][group];
        self.call(name, format!(" {resource} {value}"))?;
        self.state().limits[group][resource] = value;
        Ok(())
    }

    fn total_memory(&self, pool: PhysicalMemorySystemInfo) -> Result<u64> {
        Ok(match pool {
            PhysicalMemorySystemInfo::APPLICATION => 3000 * MB,
            PhysicalMemorySystemInfo::APPLET => 500 * MB,
            _ => panic!("nobody needs this pool"),
        })
    }

    fn used_memory(&self, pool: PhysicalMemorySystemInfo) -> Result<u64> {
        assert_eq!(pool, PhysicalMemorySystemInfo::APPLICATION);
        Ok(next(&mut self.state().used_application_memory))
    }

    fn set_unsafe_limit(&self, size: u64) -> Result {
        self.call("unsafe limit", format!(" {size}"))
    }

    fn is_trace_enabled(&self) -> Result<bool> {
        Ok(false)
    }
}

impl Registry for Console {
    fn register_program(
        &self,
        process_id: u64,
        location: ProgramLocation,
        access_control_info: &[u8],
        access_control_descriptor: &[u8],
    ) -> Result {
        let arguments = format!(
            " {process_id:#x} {:#x} {:?} {access_control_info:?} {access_control_descriptor:?}",
            location.program_id.0, location.storage_id.0
        );
        self.call("fs register", arguments)
    }

    fn unregister_program(&self, process_id: u64) -> Result {
        self.call("fs unregister", format!(" {process_id:#x}"))
    }

    fn register_process(
        &self,
        process_id: u64,
        program_id: ProgramId,
        status: OverrideStatus,
        acid_sac: &[u8],
        aci_sac: &[u8],
    ) -> Result {
        let arguments = format!(
            " {process_id:#x} {:#x} {} {acid_sac:?} {aci_sac:?}",
            program_id.0,
            status.flags.bits()
        );
        self.call("sm register", arguments)
    }

    fn unregister_process(&self, process_id: u64) -> Result {
        self.call("sm unregister", format!(" {process_id:#x}"))
    }
}

impl PreSdCardSystem for Console {
    fn wait_service(&self, _name: ServiceName) -> Result {
        Ok(())
    }

    fn wait_mitm(&self, _name: ServiceName) -> Result {
        Ok(())
    }

    fn wait_settings(&self) -> Result {
        Ok(())
    }

    fn soc_type(&self) -> Result<SocType> {
        Ok(SocType::Mariko)
    }
}

const ATTRIBUTES: ProgramAttributes = ProgramAttributes {
    platform: ams_ncm_types::ContentMetaPlatform::NX,
    content_attributes: ams_fs::ContentAttributes::empty(),
};

pub const OVERRIDE_STATUS: OverrideStatus = OverrideStatus {
    keys_held: 0,
    flags: OverrideFlags::PROGRAM_SPECIFIC,
};

impl Services for Console {
    fn program_info(
        &self,
        location: ProgramLocation,
        attributes: ProgramAttributes,
    ) -> Result<ProgramInfo> {
        assert_eq!(attributes, ATTRIBUTES);
        self.call("info", format!(" {:#x}", location.program_id.0))?;
        self.info(location.program_id)
    }

    fn program_info_with_override(
        &self,
        location: ProgramLocation,
        attributes: ProgramAttributes,
    ) -> Result<(ProgramInfo, OverrideStatus)> {
        Ok((self.program_info(location, attributes)?, OVERRIDE_STATUS))
    }

    fn pin_program(&self, location: ProgramLocation, status: OverrideStatus) -> Result<PinId> {
        assert_eq!(status, OVERRIDE_STATUS);
        self.call("pin", format!(" {:#x}", location.program_id.0))?;
        Ok(PinId(location.program_id.0))
    }

    fn unpin_program(&self, id: PinId) -> Result {
        self.call("unpin", format!(" {:#x}", id.0))
    }

    fn create_process(
        &self,
        id: PinId,
        flags: CreateProcessFlags,
        resource_limit: Handle,
        attributes: ProgramAttributes,
    ) -> Result<OwnedHandle> {
        assert_eq!(attributes, ATTRIBUTES);
        let arguments = format!(
            " {:#x} {} {}",
            id.0,
            flags.bits(),
            self.index(resource_limit)
        );
        self.call("create", arguments)?;
        let (signal, handle) = create_event()?;
        let mut state = self.state();
        let process = Process {
            id: 0x80 + state.processes.len() as u64,
            handle: handle.raw(),
            signal,
            state: ProcessState::CREATED,
        };
        state.processes.push(process);
        Ok(handle)
    }

    fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool> {
        self.info(program_id).map(|_| true)
    }

    fn disable_program_verification(&self) -> Result {
        self.call("disable verification", String::new())
    }

    fn prepare_launch_program(
        &self,
        program_id: ProgramId,
        status: OverrideStatus,
        is_application: bool,
    ) -> Result<u64> {
        assert_eq!(status, OVERRIDE_STATUS);
        self.call("prepare", format!(" {:#x} {is_application}", program_id.0))?;
        Ok(self.state().mitm_memory)
    }

    fn memory_arrangement(&self) -> MemoryArrangement {
        MemoryArrangement::Standard
    }

    fn is_program_verification_disabled(&self) -> bool {
        self.log("ask verification".into());
        self.state().is_verification_disabled
    }

    fn is_recovery_boot(&self) -> bool {
        self.state().is_recovery_boot
    }
}
