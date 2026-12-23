// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Processes for tests on the host.
//!
//! A program is a set of Rust functions, and the address of a function in the
//! process is its number. They call the kernel directly, or with
//! [`supervisor_call`] through the code that handles an exception. If that ends the
//! thread, the function does not continue and nothing that it owns is dropped.

use std::iter;
use std::mem::MaybeUninit;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, Once};
use std::vec::Vec;

use ams_kern_arch::exception::{ExceptionContext, ExceptionRegisters, ThreadFlags};
use ams_kern_arch::{context, cpu, monitor};
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::sched;
use ams_kern_base::simulation as base;
use ams_kern_base::slab::{self, KRef, Object};
use ams_kern_base::thread::{self, UserFrame};
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::capabilities::Capabilities;
use ams_kern_core::cpu::{CoreId, Priority};
use ams_kern_core::resource::Resource;
use ams_svc::abi::Registers;
use ams_svc::{CreateProcessParameter, CreateProcessParameterFlag, KernelVersion, SvcId};

use crate::debug::{self, Debug, EventSlot};
use crate::event::Event;
use crate::exception::{self, CallTable, Cause};
use crate::process::Process;
use crate::thread::Thread;
use crate::{kernel, worker};

type Function = Arc<dyn Fn(Registers) + Send + Sync>;

/// The address of the first function.
const FIRST_FUNCTION: u64 = 0x10_0000;
const FUNCTION_SIZE: u64 = 0x100;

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

fn start() {
    give_memory::<ResourceLimit>(16);
    give_memory::<Thread>(base::NUM_THREADS);
    give_memory::<Process>(base::NUM_PROCESSES);
    give_memory::<Event>(16);
    give_memory::<Debug>(4);
    debug::initialize(Vec::leak((0..64).map(|_| EventSlot::VACANT).collect()));
    sched::lock().enable_idle_count();
    context::set_user_mode(run_program);
    monitor::set_handler(answer);
    kernel::set_system_resource_limit(new_resource_limit());
    worker::start(CoreId::FIRST).expect("there are free threads");
    kernel::set_ready();
}

/// A secure monitor that only has numbers which are not random.
fn answer(_: u16, registers: &mut [u64; 8]) {
    const GENERATE_RANDOM_BYTES: u64 = 0xC300_0005;
    *registers = match registers[0] {
        GENERATE_RANDOM_BYTES => [0, 1, 2, 3, 4, 5, 6, 7],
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
    static NEXT_ID: AtomicU64 = AtomicU64::new(0x51);
    let parameter = CreateProcessParameter {
        name: *b"simulation\0\0",
        version: 1,
        program_id: 0x0100_0000_0000_1000,
        code_address: add_function(main).get(),
        code_num_pages: 1,
        flags,
        ..Default::default()
    };
    let capabilities = Capabilities::simulated(KernelVersion::SUPPORTED, calls);
    let id = NEXT_ID.fetch_add(1, Relaxed);
    Process::new_simulated(&parameter, capabilities, new_resource_limit(), id)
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
        self.base.spawn(20, move || {
            let result = run();
            slab::destroy_closed();
            *end.lock().unwrap() = Some(result);
        });
        self.base.run();
        let result = result.lock().unwrap().take();
        result.expect("the test waits forever")
    }
}
