// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the process manager needs from others.

use core::ops::RangeInclusive;

use ams_boot2::PreSdCardSystem;
use ams_ldr::{CreateProcessFlags, PinId, ProgramAttributes, ProgramInfo};
use ams_ncm_types::{ProgramId, ProgramLocation};
use ams_results::Result;
use ams_sm::OverrideStatus;
use ams_spl::MemoryArrangement;
use ams_svc::{Handle, LimitableResource, PhysicalMemorySystemInfo, ProcessState};
use ams_svc_user::OwnedHandle;

/// The calls to the kernel that only the process manager makes.
pub trait Kernel: Sync {
    /// Returns the IDs of the processes that the kernel started itself.
    fn initial_process_ids(&self) -> Result<RangeInclusive<u64>>;

    /// Writes the IDs of all processes and returns their number.
    fn process_ids(&self, ids: &mut [u64]) -> Result<usize>;

    /// Asks a process that did not start yet, or that nobody debugs, for its program.
    #[doc(alias = "GetProcessProgramId")]
    fn program_id(&self, process_id: u64) -> Result<ProgramId>;

    fn process_id(&self, process: Handle) -> Result<u64>;

    fn process_state(&self, process: Handle) -> Result<ProcessState>;

    fn start_process(&self, process: Handle, priority: i32, core: i32, stack_size: u32) -> Result;

    fn terminate_process(&self, process: Handle) -> Result;

    /// Returns the resource limit of the system, which has everything at first.
    fn system_resource_limit(&self) -> Result<Handle>;

    fn create_resource_limit(&self) -> Result<OwnedHandle>;

    fn limit_value(&self, limit: Handle, resource: LimitableResource) -> Result<i64>;

    fn current_value(&self, limit: Handle, resource: LimitableResource) -> Result<i64>;

    fn peak_value(&self, limit: Handle, resource: LimitableResource) -> Result<i64>;

    fn set_limit_value(&self, limit: Handle, resource: LimitableResource, value: u64) -> Result;

    fn total_memory(&self, pool: PhysicalMemorySystemInfo) -> Result<u64>;

    fn used_memory(&self, pool: PhysicalMemorySystemInfo) -> Result<u64>;

    /// Lets the system use memory of the pool for applications.
    fn set_unsafe_limit(&self, size: u64) -> Result;

    /// Returns whether the kernel of Atmosphère keeps memory for its trace.
    #[doc(alias = "IsKTraceEnabled")]
    fn is_trace_enabled(&self) -> Result<bool>;
}

/// The programs that have to know what a process may do.
pub trait Registry: Sync {
    /// Tells the file system server which parts the program asks for and which its owner allows.
    #[doc(alias = "fsprRegisterProgram")]
    fn register_program(
        &self,
        process_id: u64,
        location: ProgramLocation,
        access_control_info: &[u8],
        access_control_descriptor: &[u8],
    ) -> Result;

    #[doc(alias = "fsprUnregisterProgram")]
    fn unregister_program(&self, process_id: u64) -> Result;

    /// See [`Manager::register_process`](ams_sm::Manager::register_process).
    fn register_process(
        &self,
        process_id: u64,
        program_id: ProgramId,
        status: OverrideStatus,
        acid_sac: &[u8],
        aci_sac: &[u8],
    ) -> Result;

    fn unregister_process(&self, process_id: u64) -> Result;
}

/// The other programs that the process manager needs.
pub trait Services: Registry + PreSdCardSystem {
    /// See [`program_info`](ams_ldr::ProcessManager::program_info).
    fn program_info(
        &self,
        location: ProgramLocation,
        attributes: ProgramAttributes,
    ) -> Result<ProgramInfo>;

    /// See [`program_info_with_override`](ams_ldr::ProcessManager::program_info_with_override).
    fn program_info_with_override(
        &self,
        location: ProgramLocation,
        attributes: ProgramAttributes,
    ) -> Result<(ProgramInfo, OverrideStatus)>;

    fn pin_program(&self, location: ProgramLocation, status: OverrideStatus) -> Result<PinId>;

    fn unpin_program(&self, id: PinId) -> Result;

    fn create_process(
        &self,
        id: PinId,
        flags: CreateProcessFlags,
        resource_limit: Handle,
        attributes: ProgramAttributes,
    ) -> Result<OwnedHandle>;

    fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool>;

    /// Lets the loader and the file system server accept programs without a valid signature.
    fn disable_program_verification(&self) -> Result;

    /// Returns how much memory the extensions of services need for a program.
    fn prepare_launch_program(
        &self,
        program_id: ProgramId,
        status: OverrideStatus,
        is_application: bool,
    ) -> Result<u64>;

    /// Only called before 5.0.0.
    fn memory_arrangement(&self) -> MemoryArrangement;

    fn is_program_verification_disabled(&self) -> bool;

    fn is_recovery_boot(&self) -> bool;
}
