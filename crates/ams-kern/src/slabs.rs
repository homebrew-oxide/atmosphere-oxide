// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How many objects there can be, and the memory for them.
//!
//! All memory is taken once, when the kernel starts. The order of the types and
//! the gaps between them are random, so nobody can guess where an object is.

use core::mem::{self, MaybeUninit};

use ams_kern_base::process::{self, ProcessControl};
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::sched;
use ams_kern_base::slab::Object;
use ams_kern_base::thread::{self, NUM_BOOT_THREADS, ThreadControl};
use ams_kern_core::arena;
use ams_kern_core::cpu::NUM_CORES;
use ams_kern_core::scheduler::{
    HeldLock, ProcessEntry, Storage, SyncObject, ThreadEntry, WaitNodes,
};
use ams_kern_memory::boot::{BootAllocator, SpareMemory, fill_with};
use ams_kern_memory::random::Random;
use ams_kern_memory::resource::SecureSystemResource;
use ams_kern_memory::shared::SharedMemory;

use crate::debug::{self, Debug, EventSlot};
use crate::device_space::DeviceSpace;
use crate::ends::{ClientEnd, ServerEnd};
use crate::event::Event;
use crate::interrupt_event::InterruptEvent;
use crate::io::{IoPool, IoRegion};
use crate::lent_memory::{CodeMemory, TransferMemory};
use crate::light_session::LightSession;
use crate::port::{self, Port, SessionSlot};
use crate::process::Process;
use crate::process::mapped::{self, EntrySlot};
use crate::session::{self, MoreMappings, RequestSlot, Session};
use crate::thread::Thread;

/// The size of all gaps together. Upstream has larger ones, but it uses them for the
/// objects that have a number of their own here.
#[doc(alias = "KernelSlabHeapGapSize")]
const GAPS_SIZE: usize = 256 << 10;

/// How many objects of each type there can be. The limits for processes start with
/// the same numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "KSlabResourceCounts")]
pub struct Counts {
    pub processes: usize,
    /// Without the ones that start the cores.
    pub threads: usize,
    pub events: usize,
    pub interrupt_events: usize,
    pub ports: usize,
    pub shared_memories: usize,
    pub transfer_memories: usize,
    pub code_memories: usize,
    pub sessions: usize,
    pub light_sessions: usize,
    pub resource_limits: usize,
    pub debuggers: usize,
    pub device_spaces: usize,
    pub io_pools: usize,
    pub io_regions: usize,
    #[doc(alias = "SlabcountKSessionRequestMappings")]
    pub more_mappings: usize,
}

/// Objects for the time when the limit of the system has grown, see
/// [`Settings::DYNAMIC_RESOURCE_LIMITS`](crate::kernel::Settings).
///
/// Upstream has room for more of one type if there are none of the other. With these
/// numbers there are still as many page tables as there.
const SPARE_EVENTS: usize = 2048;
const SPARE_SESSIONS: usize = 1024;
const SPARE_LIGHT_SESSIONS: usize = 64;

impl Counts {
    /// Returns the usual numbers. The configuration of the kernel decides if there
    /// are more threads.
    #[doc(alias = "InitializeSlabResourceCounts")]
    pub const fn new(has_more_threads: bool) -> Self {
        Self {
            processes: 80,
            threads: if has_more_threads {
                1024 + 256 + 256
            } else {
                800
            },
            events: 900,
            interrupt_events: 100,
            ports: 384,
            shared_memories: 80,
            transfer_memories: 200,
            code_memories: 10,
            sessions: 1133,
            light_sessions: 100,
            resource_limits: 5,
            debuggers: NUM_CORES,
            device_spaces: 300,
            io_pools: 1,
            io_regions: 6,
            more_mappings: 40,
        }
    }

    const fn all_events(&self) -> usize {
        self.events + SPARE_EVENTS
    }

    const fn all_sessions(&self) -> usize {
        self.sessions + SPARE_SESSIONS
    }

    const fn all_light_sessions(&self) -> usize {
        self.light_sessions + SPARE_LIGHT_SESSIONS
    }

    /// Returns how many threads the scheduler knows.
    const fn all_threads(&self) -> usize {
        NUM_BOOT_THREADS + self.threads
    }

    /// Returns how many objects there are to wait for.
    const fn sync_objects(&self) -> usize {
        self.all_threads()
            + self.processes
            + self.all_events()
            + self.interrupt_events
            + 2 * self.ports
            + self.all_sessions()
            + self.debuggers
    }
}

/// What can only start when everything has its memory.
#[derive(Default)]
struct Tables {
    threads: &'static mut [arena::Slot<ThreadEntry>],
    wait_nodes: &'static mut [WaitNodes],
    locks: &'static mut [arena::Slot<HeldLock>],
    processes: &'static mut [arena::Slot<ProcessEntry>],
    objects: &'static mut [arena::Slot<SyncObject>],
    requests: &'static mut [RequestSlot],
    new_sessions: &'static mut [SessionSlot],
    debug_events: &'static mut [EventSlot],
    mapped: &'static mut [EntrySlot],
}

struct Setup {
    /// This is `None` if only the size matters.
    memory: Option<BootAllocator>,
    size: usize,
    counts: Counts,
    tables: Tables,
}

type Step = fn(&mut Setup);

/// Each step takes the memory for one type.
#[doc(alias = "FOREACH_SLAB_TYPE")]
const STEPS: [Step; 34] = [
    |s| s.slab::<Process>(s.counts.processes),
    |s| s.slab::<SecureSystemResource>(s.counts.processes),
    |s| s.slab::<Thread>(s.counts.threads),
    |s| s.slab::<Event>(s.counts.all_events()),
    |s| s.slab::<InterruptEvent>(s.counts.interrupt_events),
    |s| s.slab::<Port>(s.counts.ports),
    |s| s.slab::<ServerEnd<Port>>(s.counts.ports),
    |s| s.slab::<ClientEnd<Port>>(s.counts.ports),
    |s| s.slab::<SharedMemory>(s.counts.shared_memories),
    |s| s.slab::<TransferMemory>(s.counts.transfer_memories),
    |s| s.slab::<CodeMemory>(s.counts.code_memories),
    |s| s.slab::<Session>(s.counts.all_sessions()),
    |s| s.slab::<ServerEnd<Session>>(s.counts.all_sessions()),
    |s| s.slab::<ClientEnd<Session>>(s.counts.all_sessions()),
    |s| s.slab::<MoreMappings>(s.counts.more_mappings),
    |s| s.slab::<LightSession>(s.counts.all_light_sessions()),
    |s| s.slab::<ServerEnd<LightSession>>(s.counts.all_light_sessions()),
    |s| s.slab::<ClientEnd<LightSession>>(s.counts.all_light_sessions()),
    |s| s.slab::<ResourceLimit>(s.counts.resource_limits),
    |s| s.slab::<Debug>(s.counts.debuggers),
    |s| s.slab::<DeviceSpace>(s.counts.device_spaces),
    |s| s.slab::<IoPool>(s.counts.io_pools),
    |s| s.slab::<IoRegion>(s.counts.io_regions),
    |s| {
        let threads = s.values(s.counts.threads, ThreadControl::new);
        if !threads.is_empty() {
            thread::set_table(threads);
        }
    },
    |s| {
        let processes = s.values(s.counts.processes, ProcessControl::new);
        if !processes.is_empty() {
            process::set_table(processes);
        }
    },
    |s| s.tables.threads = s.values(s.counts.all_threads(), || arena::Slot::VACANT),
    |s| s.tables.wait_nodes = s.values(s.counts.all_threads(), || WaitNodes::EMPTY),
    |s| s.tables.locks = s.values(s.counts.all_threads(), || arena::Slot::VACANT),
    |s| s.tables.processes = s.values(s.counts.processes, || arena::Slot::VACANT),
    |s| s.tables.objects = s.values(s.counts.sync_objects(), || arena::Slot::VACANT),
    // Each session can have a second request that nobody has received yet.
    |s| s.tables.requests = s.values(2 * s.counts.all_sessions(), || arena::Slot::VACANT),
    |s| {
        let count = s.counts.all_sessions() + s.counts.all_light_sessions();
        s.tables.new_sessions = s.values(count, || arena::Slot::VACANT);
    },
    |s| {
        let count = s.counts.threads + s.counts.debuggers;
        s.tables.debug_events = s.values(count, || arena::Slot::VACANT);
    },
    |s| {
        let count = s.counts.shared_memories * 8 + s.counts.io_regions;
        s.tables.mapped = s.values(count, || arena::Slot::VACANT);
    },
];

impl Setup {
    fn new(memory: Option<BootAllocator>, counts: &Counts) -> Self {
        Self {
            memory,
            size: GAPS_SIZE,
            counts: *counts,
            tables: Tables::default(),
        }
    }

    /// Returns `None` if there is no memory yet.
    fn take<T>(&mut self, count: usize) -> Option<&'static mut [MaybeUninit<T>]> {
        self.size += align_of::<T>() + size_of::<T>() * count;
        let allocator = self.memory.as_mut()?;
        Some(allocator.allocate(count))
    }

    #[doc(alias = "InitializeSlabHeap")]
    fn slab<T: Object>(&mut self, count: usize) {
        if let Some(memory) = self.take(count) {
            T::slab().initialize(memory);
        }
    }

    fn values<T>(&mut self, count: usize, value: impl FnMut() -> T) -> &'static mut [T] {
        match self.take(count) {
            Some(memory) => fill_with(memory, value),
            None => &mut [],
        }
    }
}

/// Returns the size of the memory that [`initialize`] needs.
#[doc(alias = "CalculateTotalSlabHeapSize")]
pub fn required_size(counts: &Counts) -> usize {
    let mut setup = Setup::new(None, counts);
    for step in STEPS {
        step(&mut setup);
    }
    setup.size
}

/// Gives all objects their memory and starts the scheduler, but no thread yet.
/// Returns the memory that is left. Only the first core calls this, after
/// [`sched::enter_kernel`].
///
/// # Panics
///
/// Panics if there is not enough memory, or with the second call.
#[doc(alias = "InitializeSlabHeaps")]
pub fn initialize(
    memory: &'static mut [MaybeUninit<u8>],
    counts: &Counts,
    random: &Random,
) -> SpareMemory {
    let mut steps = STEPS;
    for index in 0..steps.len() {
        steps.swap(index, random.up_to(STEPS.len() - 1));
    }
    let allocator = BootAllocator::with_gaps(memory, random, steps.len(), GAPS_SIZE);
    let mut setup = Setup::new(Some(allocator), counts);
    for step in steps {
        step(&mut setup);
    }

    let tables = mem::take(&mut setup.tables);
    let storage = Storage {
        threads: tables.threads,
        wait_nodes: tables.wait_nodes,
        locks: tables.locks,
        processes: tables.processes,
        objects: tables.objects,
    };
    sched::initialize(storage, random.next_u64());
    session::initialize(tables.requests);
    port::initialize(tables.new_sessions);
    debug::initialize(tables.debug_events);
    mapped::initialize(tables.mapped);
    let allocator = setup.memory.expect("the setup has memory");
    allocator.finish()
}
