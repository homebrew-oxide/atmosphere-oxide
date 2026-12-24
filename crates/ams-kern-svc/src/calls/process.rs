// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Processes.

use ams_common::TargetFirmware;
use ams_kern::kernel::Settings;
use ams_kern::object::{FromObject, KernelObject};
use ams_kern::process::Process;
use ams_kern::{current, kernel};
use ams_kern_arch::user::{ReadUser, WriteUser};
use ams_kern_base::slab::{KRef, Object};
use ams_kern_core::address::{PAGE_SIZE, ProcessAddress};
use ams_kern_core::capabilities::{NamedRegion, check_regions};
use ams_kern_memory::layout::MAIN_MEMORY_SIZE_MAX;
use ams_kern_memory::layout::region::RegionType;
use ams_kern_memory::pages::manager::Pool;
use ams_kern_memory::tables::{AddressSpace, Region, RegionKind, RegionSizes};
use ams_results::{Result, svc};
use ams_svc::{
    CreateProcessParameter, CreateProcessParameterFlag, Handle, ProcessInfoType, UserPointer,
    UserPointerMut,
};

use super::memory::{check_array, ensure, physical_region};
use super::object;
use super::thread::{check_core, check_priority};

/// The code of a process starts at a multiple of this.
#[doc(alias = "AslrAlignment")]
const CODE_ALIGNMENT: u64 = 2 << 20;

/// The exit tag of a process that did not choose one. No version of the call that
/// the kernel supports has a parameter for it.
const NO_EXIT_TAG: i64 = -1;

/// Ends the current process.
#[doc(alias = "ExitProcess")]
pub fn exit_process() {
    Process::exit_current(NO_EXIT_TAG);
}

/// A process, or anything that belongs to one.
struct Owner(KRef<Process>);

impl FromObject for Owner {
    fn from_object(object: &KernelObject) -> Option<Self> {
        match object {
            KernelObject::Process(process) => Some(Self(process.clone())),
            KernelObject::Thread(thread) => thread.process().cloned().map(Self),
            KernelObject::Debug(debug) => Some(Self(debug.process().clone())),
            _ => None,
        }
    }

    fn from_pseudo_handle(handle: Handle) -> Option<Self> {
        (handle == Handle::CURRENT_PROCESS).then(|| Self(current::process().clone()))
    }
}

/// Returns the identifier of a process, or the one of the process of a thread.
#[doc(alias = "GetProcessId")]
pub fn get_process_id(out_id: &mut u64, handle: Handle) -> Result {
    let Owner(process) = object(handle)?;
    *out_id = process.id();
    Ok(())
}

/// The most identifiers for which a process can have memory.
const MAX_LIST_COUNT: i32 = i32::MAX / size_of::<u64>() as i32;

/// Checks the memory for a list of identifiers.
pub(super) fn check_list(out_ids: UserPointerMut<u64>, max_count: i32) -> Result<usize> {
    if !(0..=MAX_LIST_COUNT).contains(&max_count) {
        return Err(svc::OUT_OF_RANGE);
    }
    let count = max_count as usize;
    if count > 0 {
        check_array(out_ids.address(), count, size_of::<u64>())?;
    }
    Ok(count)
}

/// Writes all identifiers for which there is memory, from the lowest to the
/// highest. Returns how many there are.
pub(super) fn write_list<T: Object>(
    out_ids: UserPointerMut<u64>,
    max_count: usize,
    id: impl Fn(&KRef<T>) -> u64,
) -> Result<i32> {
    let next = |last: Option<u64>| {
        let ids = T::slab().iter().map(|object| id(&object));
        ids.filter(|&id| last.is_none_or(|last| last < id)).min()
    };
    let mut count = 0;
    let mut last = None;
    while let Some(id) = next(last) {
        if count < max_count {
            out_ids.write_at(count, &id)?;
        }
        count += 1;
        last = Some(id);
    }
    Ok(count as i32)
}

/// Returns the identifiers of all processes.
#[doc(alias = "GetProcessList")]
pub fn get_process_list(
    out_count: &mut i32,
    out_ids: UserPointerMut<u64>,
    max_count: i32,
) -> Result {
    if !kernel::settings().contains(kernel::Settings::DEBUG_MODE) {
        return Err(svc::NOT_IMPLEMENTED);
    }
    let max_count = check_list(out_ids, max_count)?;
    *out_count = write_list::<Process>(out_ids, max_count, |process| process.id())?;
    Ok(())
}

/// Lets a new process run.
#[doc(alias = "StartProcess")]
pub fn start_process(handle: Handle, priority: i32, core: i32, stack_size: u64) -> Result {
    let stack_size = stack_size
        .checked_next_multiple_of(PAGE_SIZE as u64)
        .ok_or(svc::OUT_OF_MEMORY)?;
    let process: KRef<Process> = object(handle)?;
    check_core(&process, core)?;
    let priority = check_priority(&process, priority)?;
    process.set_ideal_core(core);
    Process::run(&process, priority, stack_size as usize)
}

/// Ends a process and waits until it has.
#[doc(alias = "TerminateProcess")]
pub fn terminate_process(handle: Handle) -> Result {
    let process: KRef<Process> = object(handle)?;
    if process.is(&current::process()) {
        drop(process);
        Process::exit_current(NO_EXIT_TAG);
    }
    process.terminate(NO_EXIT_TAG)
}

/// Returns the state or the exit tag of a process.
#[doc(alias = "GetProcessInfo")]
pub fn get_process_info(out_info: &mut i64, handle: Handle, which: ProcessInfoType) -> Result {
    let process: KRef<Process> = object(handle)?;
    // Also lets a thread that is stopped with this lock run until it has released it.
    // Debuggers can see that later in the list of active threads.
    let _state = process.lock_state();
    *out_info = match which {
        ProcessInfoType::PROCESS_STATE => process.state().0.into(),
        ProcessInfoType::UNKNOWN1 => process.exit_tag(),
        _ => return Err(svc::INVALID_ENUM_VALUE),
    };
    Ok(())
}

/// Where a kind of address space can have the code of a program.
struct CodeRegion {
    region: Region,
    /// The most memory that can be mapped at once.
    max_size: usize,
}

impl CodeRegion {
    fn new(flags: CreateProcessParameterFlag) -> Result<Self> {
        let (region, limit) = match flags.address_space() {
            space if space == CreateProcessParameterFlag::ADDRESS_SPACE_32_BIT => {
                (RegionKind::MapSmall, RegionKind::MapSmall)
            }
            space if space == CreateProcessParameterFlag::ADDRESS_SPACE_32_BIT_NO_RESERVED => {
                (RegionKind::MapSmall, RegionKind::MapSmall)
            }
            space if space == CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_36 => {
                ensure(is_64_bit(flags), svc::INVALID_COMBINATION)?;
                (RegionKind::MapSmall, RegionKind::MapSmall)
            }
            space if space == CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39 => {
                ensure(is_64_bit(flags), svc::INVALID_COMBINATION)?;
                (RegionKind::MapHuge, RegionKind::Heap)
            }
            _ => return Err(svc::INVALID_ENUM_VALUE),
        };
        let space = AddressSpace::new(flags, &RegionSizes::DEFAULT);
        Ok(Self {
            region: Region::new(space.start(region), space.size(region)),
            max_size: space.size(limit),
        })
    }

    fn check(&self, address: u64, size: usize) -> Result {
        ensure(size < self.max_size, svc::INVALID_MEMORY_REGION)?;
        let start = ProcessAddress::new(address);
        let end = start.checked_add(size).ok_or(svc::INVALID_MEMORY_REGION)?;
        let is_inside = self.region.start <= start && start < end && end <= self.region.end;
        ensure(is_inside, svc::INVALID_MEMORY_REGION)
    }
}

fn is_64_bit(flags: CreateProcessParameterFlag) -> bool {
    flags.contains(CreateProcessParameterFlag::IS_64_BIT)
}

/// Returns the memory that a process gets, or `None` if there is no such memory.
fn pool(flags: CreateProcessParameterFlag) -> Option<Pool> {
    let firmware = kernel::target_firmware();
    if firmware < TargetFirmware::V5_0_0 {
        let is_secure = firmware >= TargetFirmware::V4_0_0
            && flags.contains(CreateProcessParameterFlag::DEPRECATED_USE_SECURE_MEMORY);
        return Some(match is_secure {
            true => Pool::System,
            false => Pool::Application,
        });
    }
    match flags.pool_partition() {
        pool if pool == CreateProcessParameterFlag::POOL_PARTITION_APPLICATION => {
            Some(Pool::Application)
        }
        pool if pool == CreateProcessParameterFlag::POOL_PARTITION_APPLET => Some(Pool::Applet),
        pool if pool == CreateProcessParameterFlag::POOL_PARTITION_SYSTEM => Some(Pool::System),
        pool if pool == CreateProcessParameterFlag::POOL_PARTITION_SYSTEM_NON_SECURE => {
            Some(Pool::SystemNonSecure)
        }
        _ => None,
    }
}

/// Checks everything about a new process that does not depend on other objects.
fn check_parameter(parameter: &CreateProcessParameter) -> Result<Pool> {
    let flags = parameter.flags;
    ensure(
        CreateProcessParameterFlag::from_bits(flags.bits()).is_some(),
        svc::INVALID_ENUM_VALUE,
    )?;
    // No console has memory for this one.
    ensure(
        flags.address_space() != CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_42,
        svc::INVALID_COMBINATION,
    )?;
    let region = CodeRegion::new(flags)?;
    let pool = pool(flags).ok_or(svc::INVALID_ENUM_VALUE)?;
    ensure(
        parameter.code_address.is_multiple_of(CODE_ALIGNMENT),
        svc::INVALID_ADDRESS,
    )?;
    let code = usize::try_from(parameter.code_num_pages).map_err(|_| svc::INVALID_SIZE)?;
    let resource = parameter.system_resource_num_pages;
    let resource = usize::try_from(resource).map_err(|_| svc::INVALID_SIZE)?;
    if flags.contains(CreateProcessParameterFlag::ENABLE_ADDRESS_SANITIZER) {
        let can_sanitize = flags.address_space()
            == CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39
            && resource > 0
            && kernel::settings().contains(Settings::DEBUG_MODE);
        ensure(can_sanitize, svc::INVALID_STATE)?;
    }
    region.check(parameter.code_address, code * PAGE_SIZE)?;
    ensure(
        code + resource < MAIN_MEMORY_SIZE_MAX / PAGE_SIZE,
        svc::OUT_OF_MEMORY,
    )?;
    let is_optimized = flags.contains(CreateProcessParameterFlag::OPTIMIZE_MEMORY_ALLOCATION);
    let is_application = flags.contains(CreateProcessParameterFlag::IS_APPLICATION);
    ensure(!is_optimized || is_application, svc::BUSY)?;
    Ok(pool)
}

/// Creates a process that does not run yet. The process that calls this writes the
/// code of the new one.
#[doc(alias = "CreateProcess")]
pub fn create_process(
    out_handle: &mut Handle,
    parameter: UserPointer<CreateProcessParameter>,
    capabilities: UserPointer<u32>,
    num_capabilities: i32,
) -> Result {
    let parameter = parameter.read()?;
    let count = usize::try_from(num_capabilities).map_err(|_| svc::INVALID_POINTER)?;
    if count > 0 {
        check_array(capabilities.address(), count, size_of::<u32>())?;
    }
    let pool = check_parameter(&parameter)?;
    let words = || (0..count).map(|index| capabilities.read_at(index));
    check_regions(words(), |region| {
        let region_type = match region {
            NamedRegion::OnMemoryBootImage => RegionType::ON_MEMORY_BOOT_IMAGE,
            NamedRegion::DeviceTree => RegionType::DEVICE_TREE,
        };
        physical_region(region_type).is_some()
    })?;
    let current = current::process();
    let limit = match current.get(parameter.resource_limit) {
        Ok(limit) => limit,
        Err(_) if parameter.resource_limit == Handle::INVALID => {
            kernel::system_resource_limit().clone()
        }
        Err(error) => {
            // Without an object for the process, the limit does not matter.
            ensure(Process::slab().free() > 0, svc::OUT_OF_RESOURCE)?;
            return Err(error);
        }
    };
    let process = Process::new(&parameter, words(), &limit, pool)?;
    *out_handle = current.add_handle(KernelObject::Process(process))?;
    Ok(())
}
