// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::ops::RangeInclusive;

use ams_ncm_types::ProgramId;
use ams_pm_server::Kernel;
use ams_results::Result;
use ams_svc_user::{
    DebugInfo, Handle, InfoType, InitialProcessIdRangeInfo, LimitableResource, MesosphereMetaInfo,
    OwnedHandle, PhysicalMemorySystemInfo, ProcessInfoType, ProcessState, SystemInfoType,
    create_resource_limit, debug_active_process, debug_event, info, process_id, process_info,
    process_list, resource_limit_current_value, resource_limit_limit_value,
    resource_limit_peak_value, set_resource_limit_limit_value, set_unsafe_limit, start_process,
    system_info, terminate_process,
};

/// The kernel of the console.
pub struct Console;

impl Kernel for Console {
    fn initial_process_ids(&self) -> Result<RangeInclusive<u64>> {
        let end = |end: InitialProcessIdRangeInfo| {
            let kind = SystemInfoType::INITIAL_PROCESS_ID_RANGE;
            system_info(kind, Handle::INVALID, end.0)
        };
        Ok(end(InitialProcessIdRangeInfo::MINIMUM)?..=end(InitialProcessIdRangeInfo::MAXIMUM)?)
    }

    fn process_ids(&self, ids: &mut [u64]) -> Result<usize> {
        process_list(ids)
    }

    fn program_id(&self, process_id: u64) -> Result<ProgramId> {
        let debug = debug_active_process(process_id)?;
        loop {
            if let Some(DebugInfo::CreateProcess { program_id, .. }) =
                debug_event(debug.raw())?.info()
            {
                return Ok(ProgramId(program_id));
            }
        }
    }

    fn process_id(&self, process: Handle) -> Result<u64> {
        process_id(process)
    }

    fn process_state(&self, process: Handle) -> Result<ProcessState> {
        let state = process_info(process, ProcessInfoType::PROCESS_STATE)?;
        Ok(ProcessState(state as u32))
    }

    fn start_process(&self, process: Handle, priority: i32, core: i32, stack_size: u32) -> Result {
        start_process(process, priority, core, stack_size)
    }

    fn terminate_process(&self, process: Handle) -> Result {
        terminate_process(process)
    }

    fn system_resource_limit(&self) -> Result<Handle> {
        // The kernel adds a handle, which stays open.
        let limit = info(InfoType::RESOURCE_LIMIT, Handle::INVALID, 0)?;
        Ok(Handle(limit as u32))
    }

    fn create_resource_limit(&self) -> Result<OwnedHandle> {
        create_resource_limit()
    }

    fn limit_value(&self, limit: Handle, resource: LimitableResource) -> Result<i64> {
        resource_limit_limit_value(limit, resource)
    }

    fn current_value(&self, limit: Handle, resource: LimitableResource) -> Result<i64> {
        resource_limit_current_value(limit, resource)
    }

    fn peak_value(&self, limit: Handle, resource: LimitableResource) -> Result<i64> {
        resource_limit_peak_value(limit, resource)
    }

    fn set_limit_value(&self, limit: Handle, resource: LimitableResource, value: u64) -> Result {
        set_resource_limit_limit_value(limit, resource, value)
    }

    fn total_memory(&self, pool: PhysicalMemorySystemInfo) -> Result<u64> {
        let kind = SystemInfoType::TOTAL_PHYSICAL_MEMORY_SIZE;
        system_info(kind, Handle::INVALID, pool.0)
    }

    fn used_memory(&self, pool: PhysicalMemorySystemInfo) -> Result<u64> {
        let kind = SystemInfoType::USED_PHYSICAL_MEMORY_SIZE;
        system_info(kind, Handle::INVALID, pool.0)
    }

    fn set_unsafe_limit(&self, size: u64) -> Result {
        set_unsafe_limit(size)
    }

    fn is_trace_enabled(&self) -> Result<bool> {
        let value = MesosphereMetaInfo::IS_KTRACE_ENABLED.0;
        info(InfoType::MESOSPHERE_META, Handle::INVALID, value).map(|value| value != 0)
    }
}
