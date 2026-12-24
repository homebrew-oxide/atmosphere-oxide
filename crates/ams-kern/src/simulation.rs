// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Processes for tests on the host.
//!
//! A program is a set of Rust functions, and the address of a function in the
//! process is its number. They call the kernel directly, or with
//! [`supervisor_call`] through the code that handles an exception. If that ends the
//! thread, the function does not continue and nothing that it owns is dropped.

pub mod memory_controller;

use std::iter;
use std::mem::MaybeUninit;
use std::sync::{Arc, Mutex, Once};
use std::vec::Vec;

use ams_kern_arch::exception::{ExceptionContext, ExceptionRegisters, ThreadFlags};
use ams_kern_arch::user::simulated::{Access, Page};
use ams_kern_arch::{context, cpu, monitor, user};
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::sched;
use ams_kern_base::simulation as base;
use ams_kern_base::slab::{self, KRef, Object};
use ams_kern_base::thread::{self, UserFrame};
use ams_kern_core::address::{PAGE_SIZE, ProcessAddress, VirtualAddress};
use ams_kern_core::cpu::{CoreId, CoreMask, Priority};
use ams_kern_core::resource::Resource;
use ams_kern_memory::memory::ResourceCounts;
use ams_kern_memory::pages::manager::Pool;
use ams_kern_memory::resource::SecureSystemResource;
use ams_kern_memory::shared::SharedMemory;
use ams_kern_memory::testing;
use ams_svc::abi::Registers;
use ams_svc::{CreateProcessParameter, CreateProcessParameterFlag, KernelVersion, SvcId};

use crate::debug::{self, Debug, EventSlot};
use crate::device_space::DeviceSpace;
use crate::ends::{ClientEnd, ServerEnd, TwoEnded};
use crate::event::Event;
use crate::exception::{self, CallTable, Cause};
use crate::interrupt_event::InterruptEvent;
use crate::io::{IoPool, IoRegion};
use crate::lent_memory::{CodeMemory, TransferMemory};
use crate::light_session::LightSession;
use crate::port::{self, Port, SessionSlot};
use crate::process::Process;
use crate::process::mapped::{self, EntrySlot};
use crate::session::{self, MoreMappings, RequestSlot, Session};
use crate::thread::Thread;
use crate::{kernel, memory, sleep, smmu, worker};

type Function = Arc<dyn Fn(Registers) + Send + Sync>;

/// The address of the first function. Every address space can have code there.
const FIRST_FUNCTION: u64 = 0x800_0000;
const FUNCTION_SIZE: u64 = PAGE_SIZE as u64;

static START: Once = Once::new();
static FUNCTIONS: Mutex<Vec<Function>> = Mutex::new(Vec::new());

/// The kernel, for one test at a time.
#[derive(Debug)]
pub struct Simulation {
    pub base: base::Simulation,
}

fn give_memory<T: Object>(count: usize) {
    let memory = iter::repeat_with(MaybeUninit::uninit).take(count);
    T::slab().initialize(Vec::leak(memory.collect()));
}

fn give_memory_for_ends<T: TwoEnded>(count: usize) {
    give_memory::<T>(count);
    give_memory::<ServerEnd<T>>(count);
    give_memory::<ClientEnd<T>>(count);
}

/// Finds a page of the current process.
fn find_page(address: u64, access: Access) -> Option<&'static Page> {
    let index = thread::current().process()?.key().index();
    let process = Process::slab().get(index)?;
    process
        .page_table()
        .simulated_page(ProcessAddress::new(address), access)
}

fn start() {
    const COUNTS: ResourceCounts = ResourceCounts {
        application_blocks: 512,
        system_blocks: 1024,
        block_infos: 512,
        page_buffers: base::NUM_THREADS + 32,
        thread_local_pages: 32,
        reserved_pages: 16,
    };
    monitor::set_handler(answer);
    testing::initialize(memory::get(), &COUNTS);
    user::simulated::set_table(find_page);
    give_memory::<SecureSystemResource>(4);
    give_memory::<ResourceLimit>(16);
    give_memory::<Thread>(base::NUM_THREADS);
    give_memory::<Process>(base::NUM_PROCESSES);
    give_memory::<Event>(16);
    give_memory::<Debug>(4);
    give_memory::<InterruptEvent>(4);
    give_memory_for_ends::<Port>(4);
    give_memory_for_ends::<Session>(8);
    give_memory_for_ends::<LightSession>(8);
    give_memory::<MoreMappings>(2);
    give_memory::<SharedMemory>(4);
    give_memory::<TransferMemory>(4);
    give_memory::<CodeMemory>(4);
    give_memory::<DeviceSpace>(4);
    give_memory::<IoPool>(1);
    give_memory::<IoRegion>(6);
    mapped::initialize(Vec::leak((0..16).map(|_| EntrySlot::VACANT).collect()));
    session::initialize(Vec::leak((0..16).map(|_| RequestSlot::VACANT).collect()));
    port::initialize(Vec::leak((0..16).map(|_| SessionSlot::VACANT).collect()));
    debug::initialize(Vec::leak((0..64).map(|_| EventSlot::VACANT).collect()));
    sched::lock().enable_idle_count();
    context::set_user_mode(run_program);
    kernel::set_system_resource_limit(new_resource_limit());
    smmu::initialize();
    worker::start(CoreId::FIRST).expect("there are free threads");
    // SAFETY: The simulated core never starts again, so nothing uses the address.
    #[allow(unsafe_code)]
    let result = unsafe { sleep::start_on(CoreMask::only(CoreId::FIRST), VirtualAddress::NULL) };
    result.expect("there are free threads");
    kernel::set_ready();
}

/// A secure monitor that only has numbers which are not random. Processes get their
/// arguments back. When the kernel sleeps, only the memory controller loses its
/// registers, and the core continues at once.
pub(crate) fn answer(caller: u16, registers: &mut [u64; 8]) {
    const USER: u16 = 0;
    const GENERATE_RANDOM_BYTES: u64 = 0xC300_0005;
    const CONFIGURE_CARVEOUT: u64 = 0xC300_0007;
    const READ_WRITE_REGISTER: u64 = 0xC300_0008;
    const SUSPEND_CORE: u64 = 0xC400_0001;
    if caller == USER {
        registers[0] = 0;
        return;
    }
    *registers = match registers[0] {
        GENERATE_RANDOM_BYTES => [0, 1, 2, 3, 4, 5, 6, 7],
        CONFIGURE_CARVEOUT => [0; 8],
        READ_WRITE_REGISTER => {
            let [_, address, mask, value, ..] = *registers;
            let value = if memory_controller::ADDRESSES.contains(&address) {
                memory_controller::access(address, mask as u32, value as u32)
            } else {
                0
            };
            [0, value.into(), 0, 0, 0, 0, 0, 0]
        }
        SUSPEND_CORE => {
            memory_controller::lose_power();
            [0; 8]
        }
        _ => [1, 0, 0, 0, 0, 0, 0, 0],
    };
}

/// Returns a limit that is enough for every test.
///
/// # Panics
///
/// Panics if there are too many limits.
pub fn new_resource_limit() -> KRef<ResourceLimit> {
    let limit = ResourceLimit::slab().allocate();
    let limit = limit.expect("there is a free resource limit").share();
    for which in [
        Resource::PhysicalMemory,
        Resource::Threads,
        Resource::Events,
        Resource::TransferMemories,
        Resource::Sessions,
    ] {
        limit.set_limit(which, 1 << 30).expect("nothing is in use");
    }
    limit
}

/// Runs the function that the program counter of the current thread names. The
/// thread ends with the function.
fn run_program() -> ! {
    let frame = UserFrame::current().expect("only processes have functions");
    let registers = frame.read();
    let index = (registers.pc - FIRST_FUNCTION) / FUNCTION_SIZE;
    let function = FUNCTIONS.lock().unwrap()[index as usize].clone();
    function(frame.arguments());
    drop(function);
    Thread::exit_current()
}

/// Adds a function, and returns its address in every process. It gets the first
/// registers of the thread that starts with it.
pub fn add_function(run: impl Fn(Registers) + Send + Sync + 'static) -> ProcessAddress {
    let mut functions = FUNCTIONS.lock().unwrap();
    let index = functions.len() as u64;
    functions.push(Arc::new(run));
    ProcessAddress::new(FIRST_FUNCTION + index * FUNCTION_SIZE)
}

/// Returns the capabilities of a process that can use `calls` and all cores for
/// processes.
pub fn capabilities(calls: &[SvcId]) -> Vec<u32> {
    const CORES_AND_PRIORITIES: u32 = 3 << 24 | 16 << 10 | 63 << 4 | 0x7;
    const NUM_HANDLES: u32 = 64 << 16 | 0x7FFF;
    const VERSION: u32 = KernelVersion::SUPPORTED.bits() << 15 | 0x3FFF;
    const CALLS_PER_WORD: u32 = 24;
    let mut masks = [0; 8];
    for &call in calls {
        let call = call as u32;
        masks[(call / CALLS_PER_WORD) as usize] |= 1 << (call % CALLS_PER_WORD);
    }
    let masks = (0..).zip(masks).filter(|&(_, mask)| mask != 0);
    [CORES_AND_PRIORITIES, NUM_HANDLES, VERSION]
        .into_iter()
        .chain(masks.map(|(index, mask): (u32, u32)| index << 29 | mask << 5 | 0xF))
        .collect()
}

/// Creates a process that can use `calls`, and whose main thread runs `main`.
///
/// # Panics
///
/// Panics if there are too many processes.
pub fn new_process(
    flags: CreateProcessParameterFlag,
    calls: &[SvcId],
    main: impl Fn(Registers) + Send + Sync + 'static,
) -> KRef<Process> {
    let parameter = CreateProcessParameter {
        name: *b"simulation\0\0",
        version: 1,
        program_id: 0x0100_0000_0000_1000,
        code_address: add_function(main).get(),
        code_num_pages: 1,
        flags,
        ..Default::default()
    };
    let capabilities = capabilities(calls).into_iter().map(Ok);
    Process::new(
        &parameter,
        capabilities,
        &new_resource_limit(),
        Pool::System,
    )
    .expect("there is a free process")
}

/// Starts a process with the usual priority.
///
/// # Panics
///
/// Panics if the process does not start.
pub fn run_process(process: &KRef<Process>) {
    let priority = Priority::new(44).expect("the priority exists");
    Process::run(process, priority, 0x4000).expect("the process starts");
}

/// Stops the function that calls this with an exception, after `change` has set
/// the registers that the exception finds. When this returns, the kernel has
/// handled it and the thread could continue with the registers in the result.
///
/// # Panics
///
/// Panics on a thread of the kernel.
pub fn raise(cause: Cause, change: impl FnOnce(&mut ExceptionContext)) -> ExceptionContext {
    let frame = UserFrame::current().expect("only processes run in user mode");
    let context = thread::current().context();
    let _interrupts = cpu::disable_interrupts();
    let mut registers = frame.read();
    registers.write = 0;
    change(&mut registers);
    frame.write(&registers);
    context.set_flag(ThreadFlags::IN_EXCEPTION_HANDLER);
    exception::handle(cause);
    context.clear_flag(ThreadFlags::IN_EXCEPTION_HANDLER);
    frame.read()
}

/// Makes a supervisor call from a function of a process. The program counter is
/// behind the instruction then.
///
/// # Panics
///
/// Panics on a thread of the kernel.
pub fn supervisor_call(id: u8, arguments: Registers) -> Registers {
    let frame = UserFrame::current().expect("only processes make supervisor calls");
    let class = if frame.is_64_bit() { 0x15 } else { 0x11 };
    let cause = Cause::Synchronous(ExceptionRegisters {
        esr: class << 26 | u64::from(id),
        ..Default::default()
    });
    raise(cause, |registers| {
        registers.pc += 4;
        registers.x[..arguments.len()].copy_from_slice(&arguments);
    });
    frame.arguments()
}

impl Simulation {
    /// Waits for the other tests. `calls` must be the same for all of them.
    ///
    /// # Panics
    ///
    /// Panics if the kernel does not start.
    pub fn new(calls: &'static CallTable) -> Self {
        let simulation = Self {
            base: base::Simulation::new(),
        };
        START.call_once(|| {
            exception::set_calls(calls);
            simulation.test(start);
        });
        simulation
    }

    /// Runs `run` on a thread of the kernel, together with everything that it
    /// starts, until all threads have ended or wait. Objects can only be used and
    /// dropped on such a thread.
    ///
    /// # Panics
    ///
    /// Panics if `run` itself still waits.
    pub fn test<R: Send + 'static>(&self, run: impl FnOnce() -> R + Send + 'static) -> R {
        let result = Arc::new(Mutex::new(None));
        let end = result.clone();
        let thread = self.base.spawn(20, move || {
            let result = run();
            slab::destroy_closed();
            *end.lock().unwrap() = Some(result);
        });
        self.base.run();
        drop(thread);
        let result = result.lock().unwrap().take();
        result.expect("the test waits forever")
    }
}
