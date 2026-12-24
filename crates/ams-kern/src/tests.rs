// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::string::String;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::vec::Vec;
use std::{format, vec};

use ams_kern_arch::exception::ExceptionRegisters;
use ams_kern_arch::gic::{InterruptId, Trigger};
use ams_kern_arch::{cpu, timer, user};
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::simulation::set_pending_interrupt;
use ams_kern_base::slab::{self, KRef, Object};
use ams_kern_base::thread::UserFrame;
use ams_kern_base::{sched, thread as control};
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::cpu::Priority;
use ams_kern_core::resource::Resource;
use ams_kern_core::scheduler::{RunState, Timeout};
use ams_kern_memory::shared::SharedMemory;
use ams_results::{Result, svc};
use ams_svc::abi::Registers;
use ams_svc::{
    ArbitrationType, BreakReason, CreateProcessParameterFlag, ExceptionType, Handle,
    ProcessActivity, ProcessState, SignalType, SvcId, ThreadActivity,
};

use crate::debug::{Debug, user_break};
use crate::device_space::DeviceSpace;
use crate::event::Event;
use crate::exception::{self, CallTable, Cause};
use crate::interrupt_event::InterruptEvent;
use crate::io::{IoPool, IoRegion};
use crate::kernel::{self, Settings};
use crate::lent_memory::{CodeMemory, TransferMemory};
use crate::light_session::LightSession;
use crate::object::{KernelObject, ReadableEvent, Waitable, WritableEvent};
use crate::port::Port;
use crate::process::Process;
use crate::session::{MoreMappings, Session};
use crate::simulation::{
    Simulation, add_function, new_process, raise, run_process, supervisor_call,
};
use crate::thread::{self, Thread, UserStart};
use crate::{address, current, sync};

mod debug;
mod device_space;
mod dump;
mod memory;
mod port;
mod process;
mod session;
mod sleep;
mod system_control;

const BITS_64: CreateProcessParameterFlag = CreateProcessParameterFlag::IS_64_BIT;
const BITS_32: CreateProcessParameterFlag = CreateProcessParameterFlag::empty();
/// The flags of a process with [`heap`].
const WITH_HEAP: CreateProcessParameterFlag =
    BITS_64.union(CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39);
const HEAP_SIZE: usize = 0x20_0000;
const CALLS: [SvcId; 6] = [
    SvcId::Break,
    SvcId::ExitProcess,
    SvcId::SleepThread,
    SvcId::ReturnFromException,
    SvcId::GetInfo,
    SvcId::SynchronizePreemptionState,
];
const BRK_INSTRUCTION: u64 = 0x3C << 26;

/// What the threads of a test did, in order.
#[derive(Clone, Debug, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn add(&self, entry: impl Into<String>) {
        self.0.lock().unwrap().push(entry.into());
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

static TABLE: CallTable = {
    let mut calls: [Option<fn(&mut Registers)>; 0xC0] = [None; 0xC0];
    calls[SvcId::ExitProcess as usize] =
        Some(|registers| Process::exit_current(registers[0] as i64));
    calls[SvcId::SleepThread as usize] = Some(|registers| {
        thread::sleep(Timeout::At(timer::tick() + registers[0] as i64));
    });
    calls[SvcId::ReturnFromException as usize] = Some(|registers| {
        exception::return_from_exception(match registers[0] {
            0 => Ok(()),
            _ => Err(svc::NOT_HANDLED),
        });
    });
    calls[SvcId::Break as usize] = Some(|registers| {
        user_break(BreakReason(registers[0] as u32), registers[1], registers[2]);
        *registers = [0; 8];
    });
    calls[SvcId::GetInfo as usize] =
        Some(|registers| *registers = registers.map(|value| value + 1));
    calls[SvcId::SynchronizePreemptionState as usize] = Some(|_| {
        let process = current::process();
        let mut scheduler = sched::lock();
        let current = control::current();
        if scheduler.pinned_thread(process.key(), cpu::current_core()) == Some(current.key()) {
            process.unpin_current_thread(&mut scheduler);
        }
    });
    CallTable {
        calls_64: calls,
        calls_32: calls,
    }
};

fn free_objects() -> [usize; 16] {
    [
        DeviceSpace::slab().free(),
        SharedMemory::slab().free(),
        TransferMemory::slab().free(),
        CodeMemory::slab().free(),
        IoPool::slab().free(),
        IoRegion::slab().free(),
        Port::slab().free(),
        Session::slab().free(),
        LightSession::slab().free(),
        MoreMappings::slab().free(),
        InterruptEvent::slab().free(),
        Debug::slab().free(),
        Thread::slab().free(),
        Process::slab().free(),
        Event::slab().free(),
        ResourceLimit::slab().free(),
    ]
}

/// The simulation for one test, which has to leave no object behind.
struct Kernel {
    simulation: Simulation,
    free: [usize; 16],
}

impl Kernel {
    fn new() -> Self {
        let simulation = Simulation::new(&TABLE);
        kernel::set_settings(Settings::USER_EXCEPTION_HANDLERS);
        let free = free_objects();
        Self { simulation, free }
    }

    fn run<R: Send + 'static>(&self, run: impl FnOnce() -> R + Send + 'static) -> R {
        self.simulation.test(run)
    }
}

impl Drop for Kernel {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert_eq!(free_objects(), self.free, "an object is left");
        }
    }
}

fn wait_for_state(process: &Process, state: ProcessState) {
    while process.state() != state {
        let _ = process.reset();
        sync::wait(&[process.object()], Timeout::Forever).unwrap();
    }
}

/// Runs a process until its end, and returns its exit tag.
fn run_to_end(process: &KRef<Process>) -> i64 {
    run_process(process);
    wait_for_state(process, ProcessState::TERMINATED);
    process.exit_tag()
}

/// Creates a thread of the current process.
fn new_thread(priority: i32, entry: ProcessAddress, argument: u64) -> Result<KRef<Thread>> {
    let start = UserStart {
        entry,
        arguments: [argument, 0],
        stack: ProcessAddress::new(0x3000_0000),
        priority: Priority::new(priority).unwrap(),
        virtual_core: 0,
    };
    Thread::create(&current::process(), &start)
}

fn wait_forever(_: Registers) {
    let process = current::process();
    let event = Event::new(&process).unwrap();
    let result = sync::wait(&[event.key()], Timeout::Forever);
    assert_eq!(result, Err(svc::TERMINATION_REQUESTED.into()));
}

/// Gives the current process a heap.
fn heap() -> ProcessAddress {
    let process = current::process();
    process.page_table().set_heap_size(HEAP_SIZE).unwrap()
}

fn write_user(address: ProcessAddress, words: impl IntoIterator<Item = u32>) {
    for (index, word) in words.into_iter().enumerate() {
        user::write(address + index * 4, &word).unwrap();
    }
}

fn read_user(address: ProcessAddress) -> u32 {
    user::read(address).unwrap()
}

#[test]
fn a_process_lives_as_long_as_its_threads() {
    let kernel = Kernel::new();
    let limit = kernel.run(|| {
        let log = Log::default();
        let second = add_function({
            let log = log.clone();
            move |arguments| {
                thread::sleep(Timeout::Poll);
                log.add(format!("second {:#x}", arguments[0]));
            }
        });
        let process = new_process(BITS_64, &CALLS, {
            let log = log.clone();
            move |arguments| {
                let process = current::process();
                assert_eq!(process.state(), ProcessState::RUNNING);
                let handle = Handle(arguments[1] as u32);
                let thread: KRef<Thread> = process.get(handle).unwrap();
                assert_eq!(thread.id(), current::thread().id());
                let region = thread.control().user_region().unwrap();
                assert_eq!(region.thread_handle.load(Relaxed), handle.0);
                Thread::run(&new_thread(50, second, 0xABC).unwrap()).unwrap();
                log.add(format!("main {}", arguments[0]));
            }
        });
        assert_eq!(process.state(), ProcessState::CREATED);
        assert_eq!(process.terminate(0), Err(svc::INVALID_STATE));
        assert_eq!(run_to_end(&process), -1);
        assert_eq!(log.take(), ["main 0", "second 0xabc"]);
        assert_eq!(process.reset(), Err(svc::INVALID_STATE));
        process.resource_limit().clone()
    });
    // The last thread has ended the process before itself.
    kernel.run(move || {
        for which in [Resource::Threads, Resource::PhysicalMemory] {
            assert_eq!(limit.accounts().current(which), 0, "{which:?}");
        }
    });
}

#[test]
fn a_process_ends_all_its_threads() {
    let kernel = Kernel::new();
    kernel.run(|| {
        let waiter = add_function(wait_forever);
        let main = move |_| {
            for priority in [40, 41, 50] {
                Thread::run(&new_thread(priority, waiter, 0).unwrap()).unwrap();
            }
            // This one never runs.
            let unused = new_thread(40, waiter, 0).unwrap();
            let process = current::process();
            let object = KernelObject::Thread(unused);
            process.add_handle(object).unwrap();
            drop(process);
            Process::exit_current(7);
        };
        let process = new_process(BITS_64, &CALLS, main);
        assert_eq!(run_to_end(&process), 7);
        assert_eq!(process.handle_counts().0, 0);
        assert_eq!(process.terminate(8), Ok(()));
        assert_eq!(process.exit_tag(), 7);
    });
}

#[test]
fn a_process_can_be_ended_from_outside() {
    let kernel = Kernel::new();
    let process = kernel.run(|| {
        let waiter = add_function(wait_forever);
        let process = new_process(BITS_32, &CALLS, move |arguments| {
            for _ in 0..3 {
                Thread::run(&new_thread(45, waiter, 0).unwrap()).unwrap();
            }
            wait_forever(arguments);
        });
        run_process(&process);
        process
    });
    kernel.run(move || {
        let limit = process.resource_limit().clone();
        assert_eq!(limit.accounts().current(Resource::Threads), 4);
        assert_eq!(limit.accounts().current(Resource::Events), 4);
        assert_eq!(process.terminate(3), Ok(()));
        assert_eq!(process.state(), ProcessState::TERMINATED);
        assert_eq!(process.exit_tag(), 3);
        drop(process);
        slab::destroy_closed();
        for which in [
            Resource::Threads,
            Resource::Events,
            Resource::PhysicalMemory,
        ] {
            assert_eq!(limit.accounts().current(which), 0, "{which:?}");
        }
    });
}

#[test]
fn a_failed_thread_leaves_nothing_behind() {
    let kernel = Kernel::new();
    kernel.run(|| {
        let process = new_process(BITS_64, &CALLS, |_| {
            let entry = ProcessAddress::new(0);
            let limit = current::process().resource_limit().clone();
            limit.set_limit(Resource::Threads, 12).unwrap();
            // More than one page of thread local regions.
            let threads: Vec<_> = (1..12).map(|_| new_thread(44, entry, 0).unwrap()).collect();
            assert_eq!(new_thread(44, entry, 0).err(), Some(svc::LIMIT_REACHED));
            let mut ids = vec![];
            let add = |id| {
                ids.push(id);
                Ok(())
            };
            current::process().for_each_thread_id(add).unwrap();
            assert_eq!(ids[0], current::thread().id());
            assert_eq!(
                ids[1..],
                threads.iter().map(|thread| thread.id()).collect::<Vec<_>>()
            );
            drop(threads);
            slab::destroy_closed();
            assert_eq!(limit.accounts().current(Resource::Threads), 1);
        });
        assert_eq!(run_to_end(&process), -1);
    });
}

#[test]
fn handles_name_objects_by_type() {
    let kernel = Kernel::new();
    kernel.run(|| {
        let process = new_process(BITS_64, &CALLS, |_| {
            let process = current::process();
            let event = Event::new(&process).unwrap();
            let writable = process
                .add_handle(KernelObject::WritableEvent(event.clone()))
                .unwrap();
            let readable = process
                .add_handle(KernelObject::ReadableEvent(event))
                .unwrap();
            let none = |result: Result<()>| assert_eq!(result, Err(svc::INVALID_HANDLE));
            none(process.get::<ReadableEvent>(writable).map(drop));
            none(process.get::<Waitable>(writable).map(drop));
            none(process.get::<WritableEvent>(readable).map(drop));
            none(process.get::<KRef<Thread>>(readable).map(drop));

            let waitable: Waitable = process.get(readable).unwrap();
            let wait = |timeout| sync::wait(&[process.object(), waitable.key()], timeout);
            let _ = process.reset();
            assert_eq!(wait(Timeout::Poll), Err(svc::TIMED_OUT.into()));
            process.get::<WritableEvent>(writable).unwrap().0.signal();
            assert_eq!(wait(Timeout::Poll), Ok(1));
            let event = process.get::<ReadableEvent>(readable).unwrap().0;
            assert_eq!(event.reset(), Ok(()));
            assert_eq!(event.reset(), Err(svc::INVALID_STATE));

            // The wait keeps the object after the last handle.
            process.remove_handle(writable).unwrap();
            process.remove_handle(readable).unwrap();
            none(process.remove_handle(readable));
            assert_eq!(wait(Timeout::Poll), Err(svc::TIMED_OUT.into()));

            let thread: KRef<Thread> = process.get(Handle::CURRENT_THREAD).unwrap();
            assert!(thread.is(&current::thread()));
            none(
                process
                    .get::<KRef<Process>>(Handle::CURRENT_THREAD)
                    .map(drop),
            );
            let without = process.get_without_pseudo_handle::<KRef<Thread>>(Handle::CURRENT_THREAD);
            none(without.map(drop));
        });
        assert_eq!(run_to_end(&process), -1);
    });
}

#[test]
fn interrupts_signal_their_event_once() {
    let kernel = Kernel::new();
    let new = |id| InterruptEvent::new(id, Trigger::Level);
    let event = kernel.run(move || {
        for id in [3, 30, 1023, usize::MAX] {
            assert_eq!(new(id).err(), Some(svc::OUT_OF_RANGE));
            slab::destroy_closed();
        }
        let event = new(50).unwrap();
        assert_eq!(new(50).err(), Some(svc::BUSY));
        slab::destroy_closed();
        assert_eq!(event.reset(), Err(svc::INVALID_STATE));
        event
    });
    for _ in 0..2 {
        kernel
            .simulation
            .base
            .interrupt(InterruptId::new(50).unwrap());
        let event = event.clone();
        kernel.run(move || {
            assert_eq!(sync::wait(&[event.key()], Timeout::Poll), Ok(0));
            assert_eq!(event.reset(), Ok(()));
            let poll = sync::wait(&[event.key()], Timeout::Poll);
            assert_eq!(poll, Err(svc::TIMED_OUT.into()));
        });
    }
    kernel.run(move || {
        drop(event);
        slab::destroy_closed();
        drop(new(50).unwrap());
    });
}

#[test]
fn threads_can_be_paused() {
    let kernel = Kernel::new();
    let log = Log::default();
    let process = kernel.run({
        let log = log.clone();
        move || {
            let process = new_process(BITS_64, &CALLS, move |_| {
                for count in 0..3 {
                    supervisor_call(SvcId::SleepThread as u8, [100, count, 0, 0, 0, 0, 0, 0]);
                    log.add(format!("woke up {count}"));
                }
            });
            run_process(&process);
            process
        }
    });
    let process = kernel.run(move || {
        let mut id = 0;
        process
            .for_each_thread_id(|next| {
                id = next;
                Ok(())
            })
            .unwrap();
        let thread = Thread::from_id(id).unwrap();
        let mut context = Default::default();
        let result = thread.paused_context(&mut context);
        assert_eq!(result, Err(svc::INVALID_STATE));
        thread.set_activity(ThreadActivity::PAUSED).unwrap();
        let paused = thread.set_activity(ThreadActivity::PAUSED);
        assert_eq!(paused, Err(svc::INVALID_STATE));
        thread.paused_context(&mut context).unwrap();
        assert_eq!(context.pc, process.program().code_address.get());
        process
    });
    kernel.simulation.base.advance(1000);
    assert!(log.take().is_empty());
    let process = kernel.run(move || {
        let thread = Thread::slab()
            .iter()
            .find(|thread| thread.process().is_some());
        let thread = thread.unwrap();
        process.set_activity(ProcessActivity::PAUSED).unwrap();
        thread.set_activity(ThreadActivity::RUNNABLE).unwrap();
        process
    });
    assert!(log.take().is_empty());
    kernel.run(move || {
        let is_running = process.set_activity(ProcessActivity::RUNNABLE);
        assert_eq!(is_running, Ok(()));
        let twice = process.set_activity(ProcessActivity::RUNNABLE);
        assert_eq!(twice, Err(svc::INVALID_STATE));
    });
    assert_eq!(log.take(), ["woke up 0"]);
    kernel.simulation.base.advance(1000);
    assert_eq!(log.take(), ["woke up 1", "woke up 2"]);
}

#[test]
fn calls_get_registers_and_change_them() {
    let kernel = Kernel::new();
    kernel.run(|| {
        const ALL: u64 = u64::MAX;
        let arguments = [ALL, 1, 2, 3, 4, 5, 6, 1 << 32];
        let process = new_process(BITS_64, &CALLS, move |_| {
            let results = supervisor_call(SvcId::GetInfo as u8, arguments.map(|value| value >> 1));
            assert_eq!(results, [ALL / 2 + 1, 1, 2, 2, 3, 3, 4, (1 << 31) + 1]);
        });
        assert_eq!(run_to_end(&process), -1);
        let process = new_process(BITS_32, &CALLS, move |_| {
            let results = supervisor_call(SvcId::GetInfo as u8, arguments);
            assert_eq!(results, [1 << 32, 2, 3, 4, 5, 6, 7, 1]);
        });
        assert_eq!(run_to_end(&process), -1);
    });
}

#[test]
fn a_call_without_permission_ends_the_process() {
    let kernel = Kernel::new();
    kernel.run(|| {
        kernel::set_settings(Settings::empty());
        let is_allowed = |id: SvcId, calls: &[SvcId]| {
            let process = new_process(BITS_64, calls, move |_| {
                supervisor_call(id as u8, [0; 8]);
                Process::exit_current(1);
            });
            run_to_end(&process) == 1
        };
        assert!(is_allowed(SvcId::GetInfo, &CALLS));
        assert!(!is_allowed(SvcId::GetInfo, &[SvcId::SleepThread]));
        // It would be allowed, but does not exist.
        assert!(!is_allowed(SvcId::SetHeapSize, &[SvcId::SetHeapSize]));
        // This one is only allowed while there is an exception.
        assert!(!is_allowed(SvcId::ReturnFromException, &CALLS));
        assert!(!is_allowed(SvcId::SynchronizePreemptionState, &CALLS));
    });
}

fn undefined_instruction() -> Cause {
    Cause::Synchronous(ExceptionRegisters {
        esr: BRK_INSTRUCTION,
        ..Default::default()
    })
}

#[test]
fn a_process_handles_its_exceptions() {
    let kernel = Kernel::new();
    kernel.run(|| {
        let process = new_process(BITS_64, &CALLS, |_| {
            let ((address, region), entry) = {
                let process = current::process();
                (process.local_region(), process.program().code_address.get())
            };
            let next = raise(undefined_instruction(), |registers| {
                registers.pc = 0x1234_5678;
                registers.sp = 0x7000;
                registers.x[2] = 22;
                registers.x[20] = 2020;
            });
            assert_eq!(next.pc, entry);
            assert_eq!(next.x[0], u64::from(ExceptionType::INSTRUCTION_ABORT.0));
            assert_eq!(next.sp >> 9, address.get() >> 9);
            // The handler skips the instruction.
            let info = ((next.x[1] - address.get()) / 4) as usize;
            let user = std::mem::offset_of!(ams_svc::ThreadLocalRegion, user) / 4;
            let words = &region.user[info - user..];
            assert_eq!(words[4].load(Relaxed), 22);
            assert_eq!(words[22].load(Relaxed), 0x1234_5678);
            words[22].fetch_add(4, Relaxed);

            supervisor_call(SvcId::ReturnFromException as u8, [0; 8]);
            let frame = control::UserFrame::current().unwrap().read();
            assert_eq!((frame.pc, frame.sp), (0x1234_567C, 0x7000));
            assert_eq!((frame.x[2], frame.x[20]), (22, 2020));
            assert!(!control::current().is_call_allowed(SvcId::ReturnFromException as u32));

            // The second exception inside of a handler is the end.
            raise(undefined_instruction(), |_| {});
            raise(undefined_instruction(), |_| {});
            unreachable!();
        });
        assert_eq!(run_to_end(&process), -1);
        let process = new_process(BITS_64, &CALLS, |_| {
            raise(undefined_instruction(), |_| {});
            supervisor_call(SvcId::ReturnFromException as u8, [1; 8]);
            unreachable!();
        });
        assert_eq!(run_to_end(&process), -1);
    });
}

#[test]
fn a_refused_call_clears_the_same_registers_as_others() {
    let kernel = Kernel::new();
    kernel.run(|| {
        let process = new_process(BITS_64, &CALLS, |_| {
            let refused = Cause::Synchronous(ExceptionRegisters {
                esr: 0x15 << 26 | SvcId::SetHeapSize as u64,
                ..Default::default()
            });
            raise(refused, |registers| {
                registers.pc = 0x7004;
                registers.x[..20].fill(5);
            });
            supervisor_call(SvcId::ReturnFromException as u8, [0; 8]);
            let frame = control::UserFrame::current().unwrap().read();
            assert_eq!(frame.pc, 0x7000);
            assert_eq!(frame.x[..8], [5; 8]);
            assert_eq!(frame.x[8..18], [0; 10]);
            assert_eq!(frame.x[18..20], [5; 2]);
            Process::exit_current(1);
        });
        assert_eq!(run_to_end(&process), 1);
    });
}

#[test]
fn an_interrupted_thread_can_keep_its_core() {
    let kernel = Kernel::new();
    kernel.run(|| {
        let process = new_process(BITS_64, &CALLS, |_| {
            let current = control::current();
            let region = current.user_region().unwrap();
            let interrupt = || {
                set_pending_interrupt(InterruptId::PHYSICAL_TIMER);
                raise(Cause::Interrupt, |_| {});
            };
            interrupt();
            assert!(!current.status().is_pinned());

            region.disable_count.store(1, Relaxed);
            interrupt();
            assert!(current.status().is_pinned());
            assert_eq!(region.interrupt_flag.load(Relaxed), 1);
            let is_allowed = |id| current.is_call_allowed(id as u32);
            assert!(!is_allowed(SvcId::SleepThread));
            interrupt();

            region.disable_count.store(0, Relaxed);
            supervisor_call(SvcId::SynchronizePreemptionState as u8, [0; 8]);
            assert!(!current.status().is_pinned());
            assert!(is_allowed(SvcId::SleepThread));
            assert!(!is_allowed(SvcId::SynchronizePreemptionState));

            // A pinned thread that does anything else ends the process, first with
            // its handler.
            region.disable_count.store(1, Relaxed);
            interrupt();
            supervisor_call(SvcId::SleepThread as u8, [0; 8]);
            assert!(is_allowed(SvcId::ReturnFromException));
            supervisor_call(SvcId::SleepThread as u8, [0; 8]);
            unreachable!();
        });
        assert_eq!(run_to_end(&process), -1);
    });
}

#[test]
fn a_crashed_process_waits_for_a_debugger() {
    let kernel = Kernel::new();
    kernel.run(|| {
        kernel::set_settings(Settings::empty());
        let flags = BITS_64 | CreateProcessParameterFlag::ENABLE_JIT_DEBUG;
        let process = new_process(flags, &CALLS, |_| {
            raise(undefined_instruction(), |_| {});
            unreachable!();
        });
        run_process(&process);
        wait_for_state(&process, ProcessState::CRASHED);
        assert_eq!(process.terminate(5), Ok(()));
        assert_eq!(process.exit_tag(), 5);
    });
}

#[test]
fn threads_share_a_lock_and_a_condition_variable() {
    const LOCK: u64 = 0x5000_0000;
    const KEY: u64 = 0x5000_0004;
    const FREE: u32 = Handle::INVALID.0;

    fn own_handle() -> u32 {
        let region = control::current().user_region().unwrap();
        region.thread_handle.load(Relaxed)
    }
    fn lock() {
        let old = user::update_lock(ProcessAddress::new(LOCK), own_handle(), Handle::WAIT_MASK);
        let old = old.unwrap();
        if old != FREE {
            address::lock(Handle(old & !Handle::WAIT_MASK), LOCK, own_handle()).unwrap();
        }
    }
    fn unlock() {
        let is_alone = user::update_if_equal(ProcessAddress::new(LOCK), own_handle() as i32, 0);
        if is_alone != Ok(own_handle() as i32) {
            address::unlock(LOCK).unwrap();
        }
    }

    let kernel = Kernel::new();
    user::simulated::map(LOCK, 1);
    let log = Log::default();
    let process = {
        let log = log.clone();
        kernel.run(move || {
            let worker = add_function({
                let log = log.clone();
                move |arguments| {
                    let name = arguments[0];
                    lock();
                    log.add(format!("{name} waits"));
                    address::wait_condition_variable(LOCK, KEY, own_handle(), Timeout::Forever)
                        .unwrap();
                    log.add(format!("{name} owns the lock"));
                    unlock();
                }
            });
            let process = new_process(BITS_64, &CALLS, move |_| {
                let process = current::process();
                lock();
                for (name, priority) in [(1, 43), (2, 41), (3, 42)] {
                    let thread = new_thread(priority, worker, name).unwrap();
                    let object = KernelObject::Thread(thread.clone());
                    let handle = process.add_handle(object).unwrap();
                    let region = thread.control().user_region().unwrap();
                    region.thread_handle.store(handle.0, Relaxed);
                    Thread::run(&thread).unwrap();
                }
                log.add("main unlocks");
                unlock();
                log.add("main signals one");
                address::signal_condition_variable(KEY, 1);
                lock();
                log.add("main signals all");
                address::signal_condition_variable(KEY, -1);
                assert_eq!(control::current().status().state(), RunState::Runnable);
                // The threads that wait lend their priority.
                let priority = sched::lock().priority(control::current().key());
                assert_eq!(priority.value(), 42);
                unlock();
                log.add("main ends");
            });
            assert_eq!(run_to_end(&process), -1);
            process
        })
    };
    // Thread 3 comes too late for the lock, because main runs with the priority of
    // thread 2 until it unlocks.
    let expected = [
        "main unlocks",
        "2 waits",
        "1 waits",
        "3 waits",
        "main signals one",
        "2 owns the lock",
        "main signals all",
        "3 owns the lock",
        "1 owns the lock",
        "main ends",
    ];
    assert_eq!(log.take(), expected);
    assert_eq!(user::simulated::load(LOCK, 8), [0; 8]);
    kernel.run(move || drop(process));
    user::simulated::unmap(LOCK, 1);
}

#[test]
fn addresses_wake_threads_and_change_their_value() {
    const ADDRESS: u64 = 0x5100_0000;
    let kernel = Kernel::new();
    user::simulated::map(ADDRESS, 1);
    let log = Log::default();
    kernel.run({
        let log = log.clone();
        move || {
            let waiter = add_function(move |arguments| {
                let kind = ArbitrationType::WAIT_IF_EQUAL;
                let result = address::wait(ADDRESS, kind, 0, Timeout::Forever);
                log.add(format!("{} {result:?}", arguments[0]));
            });
            let process = new_process(BITS_64, &CALLS, move |_| {
                for name in 1..4 {
                    Thread::run(&new_thread(43, waiter, name).unwrap()).unwrap();
                }
                let signal = |value, count| {
                    let kind = SignalType::SIGNAL_AND_MODIFY_BY_WAITING_COUNT_IF_EQUAL;
                    address::signal(ADDRESS, kind, value, count)
                };
                let value = || user::read::<i32>(ProcessAddress::new(ADDRESS)).unwrap();
                assert_eq!(signal(1, 1), Err(svc::INVALID_STATE));
                assert_eq!(signal(0, 1), Ok(()));
                assert_eq!(value(), 0);
                assert_eq!(signal(0, 5), Ok(()));
                assert_eq!(value(), -1);
                assert_eq!(signal(-1, 5), Ok(()));
                assert_eq!(value(), 0);

                let kind = ArbitrationType::DECREMENT_AND_WAIT_IF_LESS_THAN;
                let result = address::wait(ADDRESS, kind, 1, Timeout::Poll);
                assert_eq!((result, value()), (Err(svc::TIMED_OUT), -1));
                let result = address::wait(ADDRESS + 0x1000, kind, 1, Timeout::Poll);
                assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
            });
            assert_eq!(run_to_end(&process), -1);
        }
    });
    assert_eq!(log.take(), ["1 Ok(())", "2 Ok(())", "3 Ok(())"]);
    user::simulated::unmap(ADDRESS, 1);
}
