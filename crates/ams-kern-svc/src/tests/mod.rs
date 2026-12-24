// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Processes that make supervisor calls.

use std::vec::Vec;

use ams_kern::debug::Debug;
use ams_kern::device_space::DeviceSpace;
use ams_kern::event::Event;
use ams_kern::interrupt_event::InterruptEvent;
use ams_kern::io::{IoPool, IoRegion};
use ams_kern::kernel::{self, Settings};
use ams_kern::lent_memory::{CodeMemory, TransferMemory};
use ams_kern::light_session::LightSession;
use ams_kern::object::KernelObject;
use ams_kern::port::Port;
use ams_kern::process::Process;
use ams_kern::session::Session;
use ams_kern::simulation::{
    Simulation, add_function, capabilities, new_process, new_resource_limit, run_process,
    supervisor_call,
};
use ams_kern::thread::Thread;
use ams_kern::{current, sync};
use ams_kern_arch::timer;
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::slab::{self, KRef, Object};
use ams_kern_core::resource::Resource;
use ams_kern_core::scheduler::Timeout;
use ams_kern_memory::pages::manager::Pool;
use ams_kern_memory::shared::SharedMemory;
use ams_results::{Error, Result, svc};
use ams_svc::abi::Registers;
use ams_svc::{CreateProcessParameter, CreateProcessParameterFlag, Handle, ProcessState, SvcId};

use crate::CALLS;

mod activity;
mod address;
mod debug;
mod device_space;
mod event;
mod info;
mod io;
mod lent_memory;
mod limit;
mod memory;
mod process;
mod process_memory;
mod session;
mod sync_calls;
mod system;
mod table;
mod thread;

const BITS_64: CreateProcessParameterFlag = CreateProcessParameterFlag::IS_64_BIT;
const BITS_32: CreateProcessParameterFlag = CreateProcessParameterFlag::empty();

/// The program of the process that a test runs in.
const PROGRAM_ID: u64 = 0x0100_0000_0000_2000;

/// A handle that no process has.
const BAD_HANDLE: u64 = 0x7FFF;
const THIS_THREAD: u64 = Handle::CURRENT_THREAD.0 as u64;
const THIS_PROCESS: u64 = Handle::CURRENT_PROCESS.0 as u64;

/// Memory that no test maps.
const UNMAPPED: u64 = 0x6F00_0000;
/// The first address that a process of the tests cannot have.
const TOO_HIGH: u64 = 1 << 32;

fn free_objects() -> [usize; 15] {
    [
        InterruptEvent::slab().free(),
        Port::slab().free(),
        Session::slab().free(),
        LightSession::slab().free(),
        Debug::slab().free(),
        Thread::slab().free(),
        Process::slab().free(),
        Event::slab().free(),
        ResourceLimit::slab().free(),
        SharedMemory::slab().free(),
        TransferMemory::slab().free(),
        CodeMemory::slab().free(),
        IoPool::slab().free(),
        IoRegion::slab().free(),
        DeviceSpace::slab().free(),
    ]
}

/// What the process of a test has.
struct Start {
    flags: CreateProcessParameterFlag,
    pool: Pool,
    system_resource_num_pages: i32,
    /// Capabilities that not all processes have.
    capabilities: &'static [u32],
}

impl Default for Start {
    fn default() -> Self {
        Self {
            flags: BITS_64,
            pool: Pool::System,
            system_resource_num_pages: 0,
            capabilities: &[],
        }
    }
}

/// The simulation for one test, which has to leave no object behind.
struct Kernel {
    simulation: Simulation,
    free: [usize; 15],
}

impl Kernel {
    fn new() -> Self {
        let simulation = Simulation::new(&CALLS);
        kernel::set_settings(Settings::USER_EXCEPTION_HANDLERS | Settings::DEBUG_MODE);
        let free = free_objects();
        Self { simulation, free }
    }

    /// Runs a process that can make all calls, until it ends. The clock moves
    /// whenever everything waits for it.
    fn run(&self, flags: CreateProcessParameterFlag, main: impl Fn() + Send + Sync + 'static) {
        let start = Start {
            flags,
            ..Start::default()
        };
        self.run_with(start, main);
    }

    /// Runs a process like [`Kernel::run`] that does not start like others.
    fn run_with(&self, start: Start, main: impl Fn() + Send + Sync + 'static) {
        let base = &self.simulation.base;
        let thread = base.spawn(20, move || {
            let entry = add_function(move |_| {
                main();
                Process::exit_current(1);
            });
            let parameter = CreateProcessParameter {
                name: *b"main\0\0\0\0\0\0\0\0",
                program_id: PROGRAM_ID,
                code_address: entry.get(),
                code_num_pages: 1,
                flags: start.flags,
                system_resource_num_pages: start.system_resource_num_pages,
                ..Default::default()
            };
            let capabilities = capabilities(&all_calls());
            let capabilities = capabilities
                .iter()
                .chain(start.capabilities)
                .copied()
                .map(Ok);
            let limit = new_resource_limit();
            let process = Process::new(&parameter, capabilities, &limit, start.pool).unwrap();
            run_process(&process);
            wait_for_end(&process);
            assert_eq!(process.exit_tag(), 1, "the process did not end itself");
        });
        base.run();
        while !thread.has_ended() {
            let deadline = timer::deadline().expect("the process does not wait forever");
            base.advance(deadline - timer::tick());
        }
    }
}

impl Drop for Kernel {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert_eq!(free_objects(), self.free, "an object is left");
        }
    }
}

fn all_calls() -> Vec<SvcId> {
    (0..0xC0).filter_map(SvcId::from_raw).collect()
}

fn wait_for_end(process: &Process) {
    while process.state() != ProcessState::TERMINATED {
        let _ = process.reset();
        sync::wait(&[process.object()], Timeout::Forever).unwrap();
    }
}

/// Makes a call, and returns its result and the registers behind it.
fn call(id: SvcId, arguments: &[u64]) -> Result<[u64; 7]> {
    let mut registers: Registers = [0; 8];
    registers[..arguments.len()].copy_from_slice(arguments);
    let [result, outputs @ ..] = supervisor_call(id as u8, registers);
    Error::check(result as u32)?;
    Ok(outputs)
}

/// Checks that a call fails with an error for each set of arguments.
#[track_caller]
fn assert_errors(id: SvcId, cases: &[(&[u64], Error)]) {
    for (index, &(arguments, error)) in cases.iter().enumerate() {
        let result = call(id, arguments);
        assert_eq!(result, Err(error), "case {index}: {id:?} {arguments:x?}");
    }
}

fn add(object: KernelObject) -> u64 {
    current::process().add_handle(object).unwrap().0.into()
}

fn close(handle: u64) {
    call(SvcId::CloseHandle, &[handle]).unwrap();
}

/// Returns an event with a handle for each end, for writing and for reading.
fn new_event() -> (u64, u64) {
    let [write, read, ..] = call(SvcId::CreateEvent, &[]).unwrap();
    (write, read)
}

/// Another process that waits forever.
struct Other {
    process: KRef<Process>,
    handle: u64,
    /// The handle for its only thread.
    thread: u64,
}

impl Other {
    fn new() -> Self {
        let process = new_process(BITS_64, &[], |_| {
            let event = Event::new(&current::process()).unwrap();
            let result = sync::wait(&[event.key()], Timeout::Forever);
            assert_eq!(result.unwrap_err().error, svc::TERMINATION_REQUESTED);
        });
        run_process(&process);
        let mut threads = Thread::slab().iter();
        let thread = threads.find(|thread| thread.process().is_some_and(|own| own.is(&process)));
        let thread = add(KernelObject::Thread(thread.unwrap()));
        let handle = add(KernelObject::Process(process.clone()));
        // It has the same priority, so it only runs now.
        supervisor_call(SvcId::SleepThread as u8, [0; 8]);
        Self {
            process,
            handle,
            thread,
        }
    }

    fn end(self) {
        close(self.thread);
        close(self.handle);
        self.process.terminate(0).unwrap();
    }
}

/// Creates a thread of the current process through the calls. It does not run yet.
fn new_thread(priority: u64, argument: u64, run: impl Fn(u64) + Send + Sync + 'static) -> u64 {
    let entry = add_function(move |registers| run(registers[0]));
    let arguments = [0, entry.get(), argument, 0x3000_0000, priority, 0];
    let [handle, ..] = create_thread(arguments).unwrap();
    handle
}

/// The registers of `CreateThread` for a 64-bit process start with its second
/// one.
fn create_thread(arguments: [u64; 6]) -> Result<[u64; 7]> {
    call(SvcId::CreateThread, &arguments)
}

fn start(thread: u64) {
    call(SvcId::StartThread, &[thread]).unwrap();
}

/// Waits until a thread has ended.
fn join(thread: u64) {
    let object: KRef<Thread> = current::process().get(Handle(thread as u32)).unwrap();
    sync::wait(&[object.object()], Timeout::Forever).unwrap();
    close(thread);
    drop(object);
    slab::destroy_closed();
}
