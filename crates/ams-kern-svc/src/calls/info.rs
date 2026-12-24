// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Values about processes and the system.

use ams_common::TargetFirmware;
use ams_kern::io::IoRegion;
use ams_kern::lent_memory::TransferMemory;
use ams_kern::object::{FromObject, KernelObject};
use ams_kern::process::{Process, initial_ids};
use ams_kern::thread::Thread;
use ams_kern::{current, kernel, memory};
use ams_kern_base::sched;
use ams_kern_base::slab::KRef;
use ams_kern_core::cpu::CoreId;
use ams_kern_core::page_table::Level;
use ams_kern_core::resource::Resource;
use ams_kern_memory::pages::manager::Pool;
use ams_results::{Result, svc};
use ams_svc::{
    Handle, InfoType, InitialProcessIdRangeInfo, KernelVersion, MemoryState, MesosphereMetaInfo,
    SvcId, SystemInfoType,
};

use super::memory::ensure;
use super::object;

/// The core for [`InfoType::IDLE_TICK_COUNT`] and [`InfoType::THREAD_TICK_COUNT`]
/// that stands for all of them.
const ALL_CORES: u64 = u64::MAX;

/// A process, or the one of a debugger.
struct Subject(KRef<Process>);

impl FromObject for Subject {
    fn from_object(object: &KernelObject) -> Option<Self> {
        match object {
            KernelObject::Process(process) => Some(Self(process.clone())),
            KernelObject::Debug(debug) => Some(Self(debug.process().clone())),
            _ => None,
        }
    }

    fn from_pseudo_handle(handle: Handle) -> Option<Self> {
        KRef::<Process>::from_pseudo_handle(handle).map(Self)
    }
}

fn region_start(process: &Process, state: MemoryState) -> u64 {
    process.page_table().region(state).start.get()
}

fn region_size(process: &Process, state: MemoryState) -> u64 {
    process.page_table().region(state).size() as u64
}

/// Returns how many threads the limit of a process still allows.
fn free_threads(process: &Process) -> u64 {
    let accounts = process.resource_limit().accounts();
    (accounts.limit(Resource::Threads) - accounts.current(Resource::Threads)) as u64
}

/// Returns the function for a value, or `None` if the value is not about a process.
#[doc(alias = "GetInfoImpl")]
fn process_value(which: InfoType) -> Option<fn(&Process) -> u64> {
    Some(match which {
        InfoType::CORE_MASK => |process| process.capabilities().core_mask(),
        InfoType::PRIORITY_MASK => |process| process.capabilities().priority_mask(),
        InfoType::ALIAS_REGION_ADDRESS => |process| region_start(process, MemoryState::IPC),
        InfoType::ALIAS_REGION_SIZE => |process| region_size(process, MemoryState::IPC),
        InfoType::HEAP_REGION_ADDRESS => |process| region_start(process, MemoryState::NORMAL),
        InfoType::HEAP_REGION_SIZE => |process| region_size(process, MemoryState::NORMAL),
        InfoType::TOTAL_MEMORY_SIZE => |process| process.total_memory() as u64,
        InfoType::USED_MEMORY_SIZE => |process| process.used_memory() as u64,
        InfoType::ASLR_REGION_ADDRESS => |process| region_start(process, MemoryState::ALIAS_CODE),
        InfoType::ASLR_REGION_SIZE => |process| region_size(process, MemoryState::ALIAS_CODE),
        InfoType::STACK_REGION_ADDRESS => |process| region_start(process, MemoryState::STACK),
        InfoType::STACK_REGION_SIZE => |process| region_size(process, MemoryState::STACK),
        InfoType::SYSTEM_RESOURCE_SIZE_TOTAL => |process| process.system_resource_sizes().0 as u64,
        InfoType::SYSTEM_RESOURCE_SIZE_USED => |process| process.system_resource_sizes().1 as u64,
        InfoType::PROGRAM_ID => |process| process.program().id,
        InfoType::USER_EXCEPTION_CONTEXT_ADDRESS => |process| process.local_region().0.get(),
        InfoType::TOTAL_NON_SYSTEM_MEMORY_SIZE => |process| process.total_own_memory() as u64,
        InfoType::USED_NON_SYSTEM_MEMORY_SIZE => |process| process.used_own_memory() as u64,
        InfoType::IS_APPLICATION => |process| process.is_application().into(),
        InfoType::FREE_THREAD_COUNT => free_threads,
        InfoType::ALIAS_REGION_EXTRA_SIZE => {
            |process| process.page_table().alias_extra_size() as u64
        }
        InfoType::ADDRESS_SPACE_SIZE => {
            |process| process.page_table().address_space().size() as u64
        }
        InfoType::SHADOW_STACK_REGION_ADDRESS => {
            |process| region_start(process, MemoryState::SHADOW_STACK)
        }
        InfoType::SHADOW_STACK_REGION_SIZE => {
            |process| region_size(process, MemoryState::SHADOW_STACK)
        }
        _ => return None,
    })
}

/// Returns the first or the last identifier of the processes that start with the
/// kernel.
#[doc(alias = "GetInitialProcessIdRange")]
fn initial_process_id(which: u64) -> Result<u64> {
    match InitialProcessIdRangeInfo(which) {
        InitialProcessIdRangeInfo::MINIMUM => Ok(*initial_ids().start()),
        InitialProcessIdRangeInfo::MAXIMUM => Ok(*initial_ids().end()),
        _ => Err(svc::INVALID_COMBINATION),
    }
}

/// Returns the ticks for which a thread has run.
fn thread_ticks(handle: Handle, core: u64) -> Result<u64> {
    let core = match core {
        ALL_CORES => None,
        core => {
            let core = usize::try_from(core).ok().and_then(CoreId::from_virtual);
            Some(core.ok_or(svc::INVALID_COMBINATION)?)
        }
    };
    let thread: KRef<Thread> = object(handle)?;
    Ok(sched::cpu_time(thread.control(), core) as u64)
}

/// Returns the ticks for which the current core had nothing to do.
fn idle_ticks(core: u64) -> Result<u64> {
    let ticks = match core {
        ALL_CORES => sched::idle_time(None),
        core => usize::try_from(core)
            .ok()
            .and_then(CoreId::new)
            .and_then(|core| sched::idle_time(Some(core))),
    };
    Ok(ticks.ok_or(svc::INVALID_COMBINATION)? as u64)
}

fn add_handle(object: KernelObject) -> Result<u64> {
    Ok(current::process().add_handle(object)?.0.into())
}

/// Returns a value about this kernel.
fn meta_info(which: u64) -> Result<u64> {
    match MesosphereMetaInfo(which) {
        MesosphereMetaInfo::KERNEL_VERSION => Ok(KernelVersion::SUPPORTED.bits().into()),
        MesosphereMetaInfo::IS_KTRACE_ENABLED => Ok(0),
        MesosphereMetaInfo::IS_SINGLE_STEP_ENABLED => Ok(1),
        _ => Err(svc::INVALID_COMBINATION),
    }
}

/// Returns the offset in a large block that a mapping of this memory should have,
/// so that it can use such blocks too.
#[doc(alias = "GetHint")]
fn placement_hint(address: u64, size: usize) -> u64 {
    let block_sizes = [Level::L2.block_size(), Level::L3.contiguous_block_size()];
    let block_size = block_sizes
        .into_iter()
        .find(|block_size| size >= *block_size);
    block_size.map_or(0, |block_size| address % block_size as u64)
}

/// Returns a value about a process, a thread or the kernel.
#[doc(alias = "GetInfo")]
pub fn get_info(out: &mut u64, which: InfoType, handle: Handle, subtype: u64) -> Result {
    let no_handle = || ensure(handle == Handle::INVALID, svc::INVALID_HANDLE);
    let no_subtype = || ensure(subtype == 0, svc::INVALID_COMBINATION);
    *out = match which {
        InfoType::DEBUGGER_ATTACHED => {
            no_handle()?;
            no_subtype()?;
            current::process().is_attached_to_debugger().into()
        }
        InfoType::RESOURCE_LIMIT => {
            no_handle()?;
            no_subtype()?;
            let limit = current::process().resource_limit().clone();
            add_handle(KernelObject::ResourceLimit(limit))?
        }
        InfoType::IDLE_TICK_COUNT => {
            no_handle()?;
            idle_ticks(subtype)?
        }
        InfoType::RANDOM_ENTROPY => {
            no_handle()?;
            let process = current::process();
            let index = usize::try_from(subtype).ok();
            let entropy = index.and_then(|index| process.entropy().get(index));
            *entropy.ok_or(svc::INVALID_COMBINATION)?
        }
        InfoType::INITIAL_PROCESS_ID_RANGE => {
            // `get_system_info` has this since then.
            let is_old = kernel::target_firmware() < TargetFirmware::V5_0_0;
            ensure(is_old, svc::INVALID_ENUM_VALUE)?;
            no_handle()?;
            initial_process_id(subtype)?
        }
        InfoType::THREAD_TICK_COUNT => thread_ticks(handle, subtype)?,
        InfoType::IS_SVC_PERMITTED => {
            no_handle()?;
            let call = SvcId::SynchronizePreemptionState;
            ensure(subtype == call as u64, svc::INVALID_COMBINATION)?;
            current::process()
                .allowed_calls()
                .contains(call as u32)
                .into()
        }
        InfoType::IO_REGION_HINT => {
            no_subtype()?;
            let region: KRef<IoRegion> = object(handle)?;
            placement_hint(region.address().get(), region.size())
        }
        InfoType::TRANSFER_MEMORY_HINT => {
            no_subtype()?;
            let memory: KRef<TransferMemory> = object(handle)?;
            let pages = memory.pages();
            placement_hint(pages.address().get(), pages.size())
        }
        InfoType::MESOSPHERE_META => {
            no_handle()?;
            meta_info(subtype)?
        }
        InfoType::MESOSPHERE_CURRENT_PROCESS => {
            no_handle()?;
            no_subtype()?;
            add_handle(KernelObject::Process(current::process().clone()))?
        }
        _ => {
            let value = process_value(which).ok_or(svc::INVALID_ENUM_VALUE)?;
            no_subtype()?;
            let Subject(process) = object(handle)?;
            value(&process)
        }
    };
    Ok(())
}

/// Returns a value about the whole system.
#[doc(alias = "GetSystemInfo")]
pub fn get_system_info(
    out: &mut u64,
    which: SystemInfoType,
    handle: Handle,
    subtype: u64,
) -> Result {
    let no_handle = || ensure(handle == Handle::INVALID, svc::INVALID_HANDLE);
    let pool = || {
        no_handle()?;
        let pool = usize::try_from(subtype).ok();
        let pool = pool.and_then(|index| Pool::ALL.get(index).copied());
        pool.ok_or(svc::INVALID_COMBINATION)
    };
    let manager = memory::get().manager();
    *out = match which {
        SystemInfoType::TOTAL_PHYSICAL_MEMORY_SIZE => manager.pool_size(pool()?) as u64,
        SystemInfoType::USED_PHYSICAL_MEMORY_SIZE => {
            let pool = pool()?;
            (manager.pool_size(pool) - manager.pool_free_size(pool)) as u64
        }
        SystemInfoType::INITIAL_PROCESS_ID_RANGE => {
            no_handle()?;
            initial_process_id(subtype)?
        }
        _ => return Err(svc::INVALID_ENUM_VALUE),
    };
    Ok(())
}
