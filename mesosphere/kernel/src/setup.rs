// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Gives the kernel everything that it needs, in the right order.
//!
//! The first core does almost all of this alone. The other cores start when there
//! is a scheduler and everything else that they share.

use core::arch::asm;

use ams_kern::memory;
use ams_kern::slabs::{self, Counts};
use ams_kern::{exception, kernel, log, sleep, smmu, system_control, worker};
use ams_kern_arch::gic::InterruptController;
use ams_kern_arch::start::StartArguments;
use ams_kern_arch::{cpu, debug, timer};
use ams_kern_base::process::KERNEL_TRANSLATION;
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::slab::Object;
use ams_kern_base::{interrupt, sched, secure_monitor};
use ams_kern_boot::arrangement::{Arrangement, Input};
use ams_kern_boot::board;
use ams_kern_boot::image::{self, Handover};
use ams_kern_boot::physical::PhysicalMemory;
use ams_kern_boot::tables::Tables;
use ams_kern_core::address::{PhysicalAddress, ProcessAddress, VirtualAddress};
use ams_kern_core::cpu::{CoreBarrier, CoreId, NUM_CORES, Priority};
use ams_kern_core::resource::Resource;
use ams_kern_memory::boot;
use ams_kern_memory::layout::region::RegionType;
use ams_kern_memory::layout::{Layout, VIRTUAL_SPACE};
use ams_kern_memory::linear::LinearMap;
use ams_kern_memory::memory::{KernelMemory, ResourceCounts, Settings};
use ams_kern_memory::tables::{Region, RegionSizes};
use ams_kern_svc::CALLS;
use ams_reg::Mmio;
use mesosphere_kernel::initial_processes::InitialProcesses;

use crate::start;

/// The range of the memory controller that protects the kernel.
const KERNEL_CARVEOUT: usize = 0;

/// What the first core keeps while it changes its stack.
#[repr(C)]
pub struct State {
    /// The end of the stack for [`enter`].
    pub stack: u64,
    arrangement: Option<Arrangement>,
    layout: Layout,
    archive: image::InitialProcesses,
    /// For the other cores.
    #[doc(alias = "g_init_arguments")]
    arguments: [StartArguments; NUM_CORES],
}

static mut STATE: State = State {
    stack: 0,
    arrangement: None,
    layout: Layout::new(),
    archive: image::InitialProcesses {
        address: 0,
        kernel_address: 0,
        size: 0,
    },
    arguments: [StartArguments::EMPTY; NUM_CORES],
};

/// Keeps the cores together during the start.
static BARRIER: CoreBarrier = CoreBarrier::new();

fn wait_for_all_cores() {
    BARRIER.wait(NUM_CORES as u32);
}

/// Returns how many objects there can be. The limit of the system itself is one of
/// the resource limits.
fn counts() -> Counts {
    let counts = Counts::new(board::has_more_threads());
    Counts {
        resource_limits: counts.resource_limits + 1,
        ..counts
    }
}

/// Arranges the memory of the kernel, on a stack that is only mapped where it is.
#[doc(alias = "InitializeCorePhase1")]
pub extern "C" fn prepare(handover: &Handover) -> &'static mut State {
    // SAFETY: The start code calls this once, and nothing else uses the variable.
    let state = unsafe { &mut *(&raw mut STATE) };
    let input = Input {
        code: start::code(),
        handover: *handover,
        memory: board::main_memory(),
        firmware: start::target_firmware(),
        log_port: board::log_port(),
        has_more_threads: board::has_more_threads(),
        slab_size: slabs::required_size(&counts()),
    };
    let registers = start::registers();
    let tables = Tables::from_registers(registers.ttbr0, registers.ttbr1);
    // SAFETY: The loader has mapped the memory for page tables where it is, and only
    // left the tables there that are in use.
    let mut memory = unsafe { PhysicalMemory::new(0) };
    let arrangement = Arrangement::new(&mut memory, tables, &input, &mut state.layout);
    let stack = RegionType::KERNEL_MISC_MAIN_STACK;
    state.stack = state.layout.stack_top(CoreId::FIRST, stack).get();
    state.arrangement = Some(arrangement);
    state.archive = handover.initial_processes;
    state
}

/// Continues on the first core with the stack of its main thread.
#[doc(alias = "InitializeCorePhase2")]
#[doc(alias = "HorizonKernelMain")]
pub extern "C" fn enter(state: &'static mut State) -> ! {
    let State {
        arrangement,
        layout,
        archive,
        arguments,
        ..
    } = state;
    start::protect_code();
    let core = CoreId::FIRST;
    // SAFETY: This is the first core, and the stacks are for it.
    unsafe { enter_thread(core, layout) };
    kernel::set_target_firmware(start::target_firmware());
    system_control::configure();

    let counts = counts();
    let arrangement = arrangement.take().expect("the memory is arranged");
    let (processes, process_roots) = arrange_pools(arrangement, layout, archive, &counts);
    let memory = memory::get();
    log::initialize();
    memory.random().initialize();
    let (linear, layout) = (memory.linear(), memory.layout());
    let pages = processes.pages();
    memory
        .manager()
        .initialize(linear, layout, pages, memory.random());
    set_up_objects(memory, &counts);
    take_page_tables(memory, process_roots, counts.processes);
    set_limits(memory, &counts, &processes);
    protect_kernel(layout);
    exception::set_calls(&CALLS);

    set_interrupt_controller(layout);
    interrupt::initialize_core();
    timer::initialize();
    if kernel::settings().contains(kernel::Settings::DEBUG_MODE) {
        sched::lock().enable_idle_count();
    }
    start_other_cores(layout, arguments);
    join(core);

    // SAFETY: The start code does what this expects, and stays mapped.
    unsafe { sleep::start(start::start_code()) }.expect("there are free threads");
    let applet_memory = physical_region(layout, RegionType::DRAM_KERNEL_SECURE_APPLET_MEMORY);
    memory.set_secure_applet_memory(PhysicalAddress::new(applet_memory.start));
    smmu::initialize();
    processes.start();
    kernel::set_ready();
    end_main_thread()
}

/// Prepares another core. The first one has already done the rest.
#[doc(alias = "InvokeMain")]
extern "C" fn enter_other_core(index: usize) -> ! {
    let core = CoreId::new(index).expect("the core exists");
    // SAFETY: Each core starts once, and the stacks are for it.
    unsafe { enter_thread(core, memory::get().layout()) };
    interrupt::initialize_core();
    timer::initialize();
    join(core);
    end_main_thread()
}

/// Ends the thread that has started the core. Others run from here on.
fn end_main_thread() -> ! {
    sched::lock().exit_current_thread();
    unreachable!("a thread does not run after its end");
}

/// Turns the code that calls this into the main thread of its core, which can
/// handle exceptions from here on.
///
/// # Safety
///
/// This must be the first call on the core. Its idle and exception stacks must not
/// be in use.
unsafe fn enter_thread(core: CoreId, layout: &Layout) {
    let idle_stack = layout.stack_top(core, RegionType::KERNEL_MISC_IDLE_STACK);
    let exception_stack = layout.stack_top(core, RegionType::KERNEL_MISC_EXCEPTION_STACK);
    // SAFETY: Nothing uses the registers for floating-point numbers yet.
    unsafe {
        asm!(
            "msr cpacr_el1, xzr",
            "isb",
            options(nostack, preserves_flags)
        )
    };
    initialize_debug_registers();
    // SAFETY: As the caller promises.
    unsafe { sched::enter_kernel(core, idle_stack) };
    // SAFETY: As above.
    unsafe { exception::vectors::install(exception_stack) };
}

/// Clears all break points. Debuggers can only stop processes.
#[doc(alias = "InitializeDebugRegisters")]
fn initialize_debug_registers() {
    const NO_PROCESS: u64 = 0xFFFF_FFFF;
    /// Debug exceptions for break points, but no debug registers for processes.
    const DEBUG_CONTROL: u64 = 1 << 15 | 1 << 12;
    // SAFETY: Without break points, no debug exception can happen.
    unsafe {
        asm!(
            "msr mdscr_el1, xzr",
            "dsb sy",
            "isb",
            "msr oslar_el1, xzr",
            "dsb sy",
            "isb",
            options(nostack, preserves_flags),
        );
    }
    let last = debug::last_registers();
    (0..=last.watch_point).for_each(|index| debug::set_watch_point(index, 0, 0));
    (0..=last.break_point).for_each(|index| debug::set_break_point(index, 0, 0));
    // SAFETY: As above.
    unsafe {
        asm!(
            "msr contextidr_el1, {}",
            "dsb sy",
            "isb",
            "msr mdscr_el1, {}",
            "dsb sy",
            "isb",
            in(reg) NO_PROCESS,
            in(reg) DEBUG_CONTROL,
            options(nostack, preserves_flags),
        );
    }
}

fn physical_region(
    layout: &Layout,
    region_type: RegionType,
) -> &ams_kern_memory::layout::region::Region {
    let region = layout.physical_regions.find_type(region_type);
    region.expect("the kernel has the memory")
}

/// Removes the mapping of the loader and completes the layout. Afterwards the
/// kernel can use all memory of the system.
///
/// Returns the processes and where the root tables of all processes go.
fn arrange_pools(
    arrangement: Arrangement,
    layout: &'static mut Layout,
    archive: &image::InitialProcesses,
    counts: &Counts,
) -> (InitialProcesses, PhysicalAddress) {
    let distance = arrangement.distance;
    // SAFETY: The page tables are mapped at this distance, and nothing else uses them.
    let mut tables = unsafe { PhysicalMemory::new(distance) };
    let roots = arrangement.finish(&mut tables, start::start_code(), counts.processes, layout);

    let start = physical_region(layout, RegionType::DRAM_KERNEL_SECURE_APPLET_MEMORY).start;
    let end = layout.physical_regions.extents(RegionType::DRAM).end;
    let address = core::ptr::with_exposed_provenance_mut((start + distance) as usize);
    // SAFETY: The arrangement has mapped all memory behind the kernel and its slabs at
    // this distance.
    let linear =
        unsafe { LinearMap::new(PhysicalAddress::new(start), address, (end - start) as usize) };
    let memory = memory::get();
    let linear = memory.set_linear_map(linear);

    let archive_start = PhysicalAddress::new(archive.address);
    let processes = InitialProcesses::new(linear, archive_start, archive.size as usize);
    let secure_size = || processes.secure_memory_size(linear);
    layout.add_pools(&board::pool_sizes(kernel::target_firmware(), secure_size));
    memory.set_layout(layout);
    (processes, roots)
}

/// Gives the objects of the kernel their memory.
fn set_up_objects(memory: &'static KernelMemory, counts: &Counts) {
    let layout = memory.layout();
    let slabs = layout.virtual_regions.find_type(RegionType::KERNEL_SLAB);
    let slabs = slabs.expect("the kernel has space for objects");
    // SAFETY: The arrangement has mapped this region, and it is only for the slabs.
    let slabs = unsafe { boot::claim(VirtualAddress::new(slabs.start), slabs.size()) };
    slabs::initialize(slabs, counts, memory.random());

    let heap = physical_region(layout, RegionType::DRAM_KERNEL_TABLE_HEAP);
    memory.initialize_resources(
        PhysicalAddress::new(heap.start),
        heap.size(),
        &ResourceCounts::new(counts.processes, counts.threads),
        kernel::settings().contains(kernel::Settings::DYNAMIC_RESOURCE_LIMITS),
    );
}

/// Lets the kernel change its own page table.
fn take_page_tables(
    memory: &'static KernelMemory,
    process_roots: PhysicalAddress,
    num_processes: usize,
) {
    let registers = start::registers();
    let [_, root] = Tables::from_registers(registers.ttbr0, registers.ttbr1).roots();
    let region = |start, end| Region {
        start: ProcessAddress::new(start),
        end: ProcessAddress::new(end),
    };
    let virtual_region = |region_type| {
        let found = memory.layout().virtual_regions.find_type(region_type);
        let found = found.expect("the kernel has space for its mappings");
        region(found.start, found.end())
    };
    memory.initialize_page_tables(
        root,
        region(VIRTUAL_SPACE.start, VIRTUAL_SPACE.end),
        virtual_region(RegionType::KERNEL_STACK),
        virtual_region(RegionType::KERNEL_TEMP),
        process_roots,
        num_processes,
    );
    // SAFETY: Only the start page is left in this table, which always exists.
    unsafe { KERNEL_TRANSLATION.set(registers.ttbr0) };
}

/// Creates the limit of the system, and takes what is already in use from it.
#[doc(alias = "InitializePhase1Base")]
fn set_limits(memory: &'static KernelMemory, counts: &Counts, processes: &InitialProcesses) {
    let (total_size, kernel_size) = memory.layout().memory_sizes();
    let limit = ResourceLimit::slab().allocate();
    let limit = limit.expect("there is a free resource limit").share();
    for (which, value) in [
        (Resource::PhysicalMemory, total_size),
        (Resource::Threads, counts.threads),
        (Resource::Events, counts.events),
        (Resource::TransferMemories, counts.transfer_memories),
        (Resource::Sessions, counts.sessions),
    ] {
        limit
            .set_limit(which, value as i64)
            .expect("nothing is in use");
    }
    let pages = processes.pages();
    for size in [kernel_size, pages.end - pages.start] {
        let is_free = limit.reserve(Resource::PhysicalMemory, size as i64);
        assert!(is_free, "the kernel needs too much memory");
    }
    memory.set_insecure_limit(limit.clone());
    kernel::set_system_resource_limit(limit);

    let settings = kernel::settings();
    memory.set_settings(Settings {
        fills_memory: settings.contains(kernel::Settings::DEBUG_MEMORY_FILL),
        region_sizes: RegionSizes::for_memory_size(total_size),
        is_debug_mode: settings.contains(kernel::Settings::DEBUG_MODE),
    });
}

/// Protects the memory of the kernel from devices.
fn protect_kernel(layout: &Layout) {
    let protected = layout
        .physical_regions
        .extents(RegionType::CARVEOUT_PROTECTED);
    let start = PhysicalAddress::new(protected.start);
    let size = (protected.end - protected.start) as usize;
    secure_monitor::protect_memory(KERNEL_CARVEOUT, start, size);
}

fn set_interrupt_controller(layout: &Layout) {
    let address = |device| layout.device_address(device).get() as usize;
    // SAFETY: The kernel has mapped the registers for this.
    let distributor = unsafe { Mmio::new(address(RegionType::INTERRUPT_DISTRIBUTOR)) };
    // SAFETY: As above.
    let interface = unsafe { Mmio::new(address(RegionType::INTERRUPT_CPU_INTERFACE)) };
    interrupt::set_controller(InterruptController::new(distributor, interface));
}

#[doc(alias = "TurnOnAllCores")]
fn start_other_cores(layout: &Layout, arguments: &'static mut [StartArguments; NUM_CORES]) {
    let entry = (enter_other_core as *const ()).expose_provenance() as u64;
    for (core, arguments) in CoreId::all().zip(arguments).skip(1) {
        let stack = layout.stack_top(core, RegionType::KERNEL_MISC_MAIN_STACK);
        *arguments = StartArguments::new(stack.get(), entry, core.index() as u64);
        // SAFETY: The stack is for this core, which is not running yet.
        unsafe { start::start_core(core, arguments) }.expect("the monitor starts the core");
    }
}

/// Starts to run threads, together with the other cores.
fn join(core: CoreId) {
    wait_for_all_cores();
    sched::activate();
    // SAFETY: The core has its vectors, its timer and its part of the interrupt
    // controller, and no guard keeps interrupts away.
    unsafe { cpu::enable_interrupts() };
    wait_for_all_cores();
    let is_last = core.index() == NUM_CORES - 1;
    let rotated = if is_last { 63 } else { 59 };
    let rotated = Priority::new(rotated).expect("the priority exists");
    worker::set_rotated_priority(core, rotated);
    if is_last {
        worker::start(core).expect("there are free threads");
    }
    wait_for_all_cores();
}
