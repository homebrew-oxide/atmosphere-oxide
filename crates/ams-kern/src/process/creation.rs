// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How a process gets what it consists of.

use core::ops::RangeInclusive;
use core::sync::atomic::AtomicU64;
use core::sync::atomic::Ordering::Relaxed;

use ams_kern_arch::gic::InterruptId;
use ams_kern_base::resource_limit::{Reservation, ResourceLimit};
use ams_kern_base::slab::{KRef, Object, UniqueRef};
use ams_kern_base::{interrupt, sched};
use ams_kern_core::address::{PhysicalAddress, ProcessAddress};
use ams_kern_core::capabilities::{Capabilities, Environment, NamedRegion};
use ams_kern_core::cpu::Priority;
use ams_kern_core::memory::{Permission, State};
use ams_kern_core::resource::Resource;
use ams_kern_memory::layout::region::RegionType;
use ams_kern_memory::pages::group::PageGroup;
use ams_kern_memory::pages::manager::{Direction, Placement, Pool};
use ams_kern_memory::resource::{SecureSystemResource, SystemResource};
use ams_kern_memory::tables::{ProcessPageTable, ProcessParameters, Region};
use ams_results::{Result, svc};
use ams_svc::{CreateProcessParameter, CreateProcessParameterFlag, KernelVersion, MemoryState};

use super::{PAGE_SIZE, Process};
use crate::memory;

/// The identifiers that processes can have if they start with the kernel.
const INITIAL_IDS: RangeInclusive<u64> = 1..=0x50;

static NEXT_INITIAL_ID: AtomicU64 = AtomicU64::new(*INITIAL_IDS.start());
static NEXT_ID: AtomicU64 = AtomicU64::new(*INITIAL_IDS.end() + 1);

/// Returns the identifiers of the processes that have started with the kernel.
#[doc(alias = "GetInitialProcessIdMin")]
#[doc(alias = "GetInitialProcessIdMax")]
pub fn initial_ids() -> RangeInclusive<u64> {
    *INITIAL_IDS.start()..=NEXT_INITIAL_ID.load(Relaxed) - 1
}

/// Gives a new process what its capabilities name.
struct Devices<'a> {
    table: &'a ProcessPageTable,
}

impl Environment for Devices<'_> {
    fn map_io(&mut self, address: PhysicalAddress, size: usize, permission: Permission) -> Result {
        self.table.map_io(address, size, permission)
    }

    fn map_static(
        &mut self,
        address: PhysicalAddress,
        size: usize,
        permission: Permission,
    ) -> Result {
        self.table.map_static(address, size, permission)
    }

    fn map_region(&mut self, region: NamedRegion, permission: Permission) -> Result {
        let region = match region {
            NamedRegion::OnMemoryBootImage => RegionType::ON_MEMORY_BOOT_IMAGE,
            NamedRegion::DeviceTree => RegionType::DEVICE_TREE,
        };
        self.table.map_region(region, permission)
    }

    fn is_interrupt_defined(&self, id: u32) -> bool {
        InterruptId::new(id as usize).is_some_and(interrupt::is_defined)
    }
}

fn code_of(parameter: &CreateProcessParameter) -> Option<Region> {
    let size = usize::try_from(parameter.code_num_pages)
        .ok()?
        .checked_mul(PAGE_SIZE)?;
    let start = ProcessAddress::new(parameter.code_address);
    let end = start.checked_add(size)?;
    Some(Region { start, end })
}

/// Creates the address space of a process.
#[inline(never)]
fn prepare(
    process: &mut UniqueRef<Process>,
    parameter: &CreateProcessParameter,
    code: Region,
    limit: &KRef<ResourceLimit>,
    pool: Pool,
) -> Result {
    let memory = memory::get();
    let flags = parameter.flags;
    let is_application = flags.contains(CreateProcessParameterFlag::IS_APPLICATION);
    if is_application {
        memory.random().reseed();
    }
    let resource = match parameter.system_resource_num_pages as usize {
        0 if is_application => SystemResource::Application(memory),
        0 => SystemResource::System(memory),
        num_pages => {
            let size = num_pages * PAGE_SIZE;
            let resource = SecureSystemResource::create(memory, size, Some(limit), pool)?;
            SystemResource::Secure(resource)
        }
    };
    process.pool = pool;
    process.resource = Some(resource.clone());
    let has_aslr = flags.contains(CreateProcessParameterFlag::ENABLE_ASLR);
    let process_index = process.index();
    process.page_table.initialize(&ProcessParameters {
        flags,
        placement: Placement {
            pool,
            direction: match has_aslr {
                true => Direction::FromFront,
                false => Direction::FromBack,
            },
        },
        code,
        resource,
        limit: limit.clone(),
        process_index,
    })?;
    if !process
        .page_table
        .can_contain(code.start, code.size(), MemoryState::CODE)
    {
        return Err(svc::INVALID_MEMORY_REGION);
    }
    Ok(())
}

/// Reads the capabilities of a process and maps what they name.
// They are large, and the stack of the thread is not.
#[inline(never)]
fn read_capabilities(
    process: &mut UniqueRef<Process>,
    capabilities: impl IntoIterator<Item = Result<u32>>,
) -> Result {
    let mut devices = Devices {
        table: &process.page_table,
    };
    process.capabilities = Capabilities::for_process(capabilities, &mut devices)?;
    Ok(())
}

/// The first version of the kernel in which devices cannot use code.
const FIRST_WITH_PRIVATE_CODE: u32 = 26;

/// Finishes a process whose memory is ready. Nobody can see it before this.
#[inline(never)]
fn finish(process: &mut UniqueRef<Process>, parameter: &CreateProcessParameter, id: u64) -> Result {
    let version = process.capabilities.kernel_version();
    if !(KernelVersion::REQUIRED..=KernelVersion::SUPPORTED).contains(&version) {
        return Err(svc::INVALID_COMBINATION);
    }
    if version.major() < FIRST_WITH_PRIVATE_CODE {
        process.page_table.share_code_with_devices();
    }
    let region = process.local_pages.create(&process.page_table)?;
    process.local_region = Some(region);
    process.program = parameter.into();
    process.max_memory = process.page_table.region(MemoryState::NORMAL).size();
    process.entropy = core::array::from_fn(|_| memory::random());

    let index = process.index();
    let control = ams_kern_base::process::at(index);
    let priority = Priority::new(process.capabilities.priority_mask().trailing_zeros() as i32)
        .unwrap_or(Priority::LOWEST);
    // SAFETY: The table exists until the end of the process, when it has no
    // threads anymore. Even then, its first level is always the one of a table.
    unsafe { control.translation().set(process.page_table.translation()) };
    let mut scheduler = sched::lock();
    let key = scheduler
        .add_process(index, control.status(), priority)
        .expect("the scheduler has an object for each process");
    process.names = Some((key, scheduler.process_object(key)));
    control.initialize(key, id);
    Ok(())
}

impl Process {
    /// Creates a process with code that is not there yet. The memory for it is new,
    /// and the process that creates this one has to write it.
    ///
    /// `capabilities` can come from that process too, so reading one can fail.
    ///
    /// # Panics
    ///
    /// Panics if the code is outside of the region that the address space has for
    /// it.
    #[doc(alias = "Initialize")]
    pub fn new(
        parameter: &CreateProcessParameter,
        capabilities: impl IntoIterator<Item = Result<u32>>,
        limit: &KRef<ResourceLimit>,
        pool: Pool,
    ) -> Result<KRef<Self>> {
        let code = code_of(parameter).ok_or(svc::INVALID_MEMORY_REGION)?;
        let mut process = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        let memory = Reservation::new(limit, Resource::PhysicalMemory, code.size() as i64)
            .ok_or(svc::LIMIT_REACHED)?;
        prepare(&mut process, parameter, code, limit, pool)?;
        process.page_table.map_new_at(
            code.start,
            code.size() / PAGE_SIZE,
            State::CODE,
            Permission::KERNEL_READ | Permission::NOT_MAPPED,
        )?;
        read_capabilities(&mut process, capabilities)?;

        let id = NEXT_ID.fetch_add(1, Relaxed);
        finish(&mut process, parameter, id)?;
        let is_secure = process
            .resource
            .as_ref()
            .is_some_and(SystemResource::is_secure);
        let is_optimized = parameter
            .flags
            .contains(CreateProcessParameterFlag::OPTIMIZE_MEMORY_ALLOCATION);
        if is_secure && is_optimized {
            memory::get().manager().set_optimized_process(id, pool)?;
        }
        process.resource_limit = Some(limit.clone());
        // The process releases it at its end.
        memory.commit();
        Ok(process.share())
    }

    /// Creates a process that starts with the kernel, from pages with its code.
    /// They already count for the limit. An immortal process never ends completely.
    ///
    /// # Panics
    ///
    /// Panics if there are too many such processes or if the code is too large.
    #[doc(alias = "Initialize")]
    pub fn new_initial(
        parameter: &CreateProcessParameter,
        code: &PageGroup,
        capabilities: &[u32],
        limit: &KRef<ResourceLimit>,
        pool: Pool,
        is_immortal: bool,
    ) -> Result<KRef<Self>> {
        let region = code_of(parameter).expect("the code fits into the address space");
        let mut process = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        prepare(&mut process, parameter, region, limit, pool)?;
        process.is_immortal = is_immortal;
        process
            .page_table
            .map_group(region.start, code, State::CODE, Permission::KERNEL_READ)?;
        let mut devices = Devices {
            table: &process.page_table,
        };
        process.capabilities = Capabilities::for_initial_process(capabilities, &mut devices)?;

        let id = NEXT_INITIAL_ID.fetch_add(1, Relaxed);
        assert!(INITIAL_IDS.contains(&id), "there are too many processes");
        finish(&mut process, parameter, id)?;
        process.resource_limit = Some(limit.clone());
        Ok(process.share())
    }
}
