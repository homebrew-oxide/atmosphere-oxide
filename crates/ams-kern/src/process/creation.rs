// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How a process gets what it consists of. Only the simulation has memory for
//! processes so far.

use ams_kern_base::resource_limit::{Reservation, ResourceLimit};
use ams_kern_base::sched;
use ams_kern_base::slab::{KRef, Object, UniqueRef};
use ams_kern_core::capabilities::Capabilities;
use ams_kern_core::cpu::Priority;
use ams_kern_core::resource::Resource;
use ams_results::{Result, svc};
use ams_svc::{CreateProcessParameter, KernelVersion};

use super::{PAGE_SIZE, Process};
use crate::memory;

/// Finishes a process whose memory is ready.
fn finish(
    process: &mut UniqueRef<Process>,
    parameter: &CreateProcessParameter,
    id: u64,
    max_memory: usize,
) -> Result {
    let version = process.capabilities.kernel_version();
    if !(KernelVersion::REQUIRED..=KernelVersion::SUPPORTED).contains(&version) {
        return Err(svc::INVALID_COMBINATION);
    }
    process.local_region = Some(process.new_thread_local_region()?);
    process.program = parameter.into();
    process.max_memory = max_memory;
    process.entropy = core::array::from_fn(|_| memory::random());

    let index = process.index();
    let control = ams_kern_base::process::at(index);
    let priority = Priority::new(process.capabilities.priority_mask().trailing_zeros() as i32)
        .unwrap_or(Priority::LOWEST);
    let mut scheduler = sched::lock();
    let key = scheduler
        .add_process(index, control.status(), priority)
        .expect("the scheduler has an object for each process");
    process.names = Some((key, scheduler.process_object(key)));
    control.initialize(key, id);
    Ok(())
}

impl Process {
    /// Creates a process without a program for the simulation.
    pub(crate) fn new_simulated(
        parameter: &CreateProcessParameter,
        capabilities: Capabilities,
        limit: KRef<ResourceLimit>,
        id: u64,
    ) -> Result<KRef<Self>> {
        let code_size = parameter.code_num_pages as usize * PAGE_SIZE;
        let memory = Reservation::new(&limit, Resource::PhysicalMemory, code_size as i64)
            .ok_or(svc::LIMIT_REACHED)?;
        let mut process = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        process.capabilities = capabilities;
        finish(&mut process, parameter, id, 1 << 30)?;
        process.resource_limit = Some(limit);
        memory.commit();
        Ok(process.share())
    }
}
