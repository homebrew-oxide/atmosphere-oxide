// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A system module that checks threads, timers, sessions and memory.
//!
//! It prints a line for every check and ends with `system-module: all checks passed`. After a crash
//! it prints where that was. The lines go to `OutputDebugString`.

#![cfg_attr(target_os = "horizon", no_std, no_main)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::alloc::Layout;
use core::fmt::{self, Write};

use ams_common::{FatalErrorContext, TargetFirmware};
use ams_mem::{StandardAllocator, StaticHeap, StaticMemory};
use ams_os::memory::MEMORY_BLOCK_UNIT_SIZE;
use ams_os::thread::{self, IdealCore, JoinHandle, ThreadLocalSlot, ThreadOptions, ThreadStorage};
use ams_os::{
    ClearMode, ConditionVariable, Event, MemoryBlock, MessageQueue, MultiWaitHolder, Mutex,
    SystemEvent, TimerEvent, TransferMemory, expect_success, flush_data_cache, reply_and_receive,
    set_memory_heap_size, system_tick, tick_to_time_span, try_wait_any, wait_any,
};
use ams_results::{os, svc};
use ams_runtime::{SystemModule, system_module};
use ams_svc_user::ipc::{
    MessageBuffer, MessageCounts, MessageHeader, MessageLayout, SpecialHeader,
};
use ams_svc_user::{
    MemoryPermission, create_session, exit_process, output_debug_string, send_sync_request,
    with_thread_local_region,
};
use ams_util::TimeSpan;

#[cfg_attr(target_os = "horizon", global_allocator)]
static HEAP: StaticHeap<0x1_0000> = StaticHeap::new();

static WORKERS: [ThreadStorage<0x4000>; 2] = [const { ThreadStorage::new() }; 2];

const PRIORITY: i32 = thread::DEFAULT_PRIORITY;

/// Text for one call. What does not fit is cut off.
struct Line {
    text: [u8; 0x80],
    size: usize,
}

impl Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let free = &mut self.text[self.size..];
        let count = text.len().min(free.len());
        free[..count].copy_from_slice(&text.as_bytes()[..count]);
        self.size += count;
        Ok(())
    }
}

fn print(text: fmt::Arguments<'_>) {
    let mut line = Line {
        text: [0; 0x80],
        size: 0,
    };
    let _ = writeln!(line, "system-module: {text}");
    // There is nobody else to tell about an error.
    let _ = output_debug_string(&line.text[..line.size]);
}

fn check_heap() {
    let free = HEAP.total_free_size();
    let boxed = Box::new([0x5A_u8; 0x100]);
    let mut numbers = Vec::new();
    numbers.extend(0..1000_u32);
    assert_eq!(numbers.iter().sum::<u32>(), 499_500);
    assert!(boxed.iter().all(|&byte| byte == 0x5A));
    if cfg!(target_os = "horizon") {
        assert!(HEAP.total_free_size() < free);
        drop((boxed, numbers));
        assert_eq!(HEAP.total_free_size(), free);
    }
}

fn check_threads() {
    static COUNT: Mutex<u32> = Mutex::new(0);
    static IS_EVEN: ConditionVariable = ConditionVariable::new();

    let threads = WORKERS.each_ref().map(|storage| {
        let options = ThreadOptions::new("counter", PRIORITY);
        let main = || {
            for _ in 0..500 {
                *COUNT.lock() += 1;
                IS_EVEN.notify_all();
                thread::yield_now();
            }
        };
        expect_success(storage.spawn(&options, main))
    });
    let mut count = COUNT.lock();
    while *count < 1000 {
        IS_EVEN.wait(&mut count);
    }
    drop(count);
    for thread in threads {
        thread.join();
    }
}

/// Threads on all cores take the lock of the heap as the first thing they do, and at the same time.
fn check_new_threads_on_the_heap() {
    const COUNT: usize = 8;
    static THREADS: [ThreadStorage<0x2000>; COUNT] = [const { ThreadStorage::new() }; COUNT];

    let free = HEAP.total_free_size();
    let cores = thread::available_cores();
    let cores = (0..64).filter(|core| cores >> core & 1 != 0).cycle();
    for round in 0..50 {
        let mut threads = Vec::new();
        for ((number, storage), core) in THREADS.iter().enumerate().zip(cores.clone()) {
            let mark = (round * COUNT + number) as u8;
            let options = ThreadOptions::new("allocator", PRIORITY).on_core(IdealCore::Core(core));
            let thread = storage.create(&options, move || {
                let mut blocks = Vec::new();
                for size in (0x10..0x100).step_by(0x10) {
                    blocks.push(vec![mark; size]);
                }
                assert!(blocks.iter().flatten().all(|&byte| byte == mark));
            });
            threads.push(expect_success(thread));
        }
        threads.iter().for_each(JoinHandle::start);
        threads.into_iter().for_each(JoinHandle::join);
    }
    assert_eq!(HEAP.total_free_size(), free);
}

fn check_thread_local_storage() {
    let slot = expect_success(ThreadLocalSlot::new(None));
    slot.set(7);
    let options = ThreadOptions::new("storage", PRIORITY);
    static RESULT: Mutex<usize> = Mutex::new(1);
    let thread = WORKERS[0].spawn(&options, move || {
        *RESULT.lock() = slot.get();
        slot.set(8);
    });
    expect_success(thread).join();
    assert_eq!(*RESULT.lock(), 0);
}

fn check_time() {
    let start = system_tick();
    thread::sleep(TimeSpan::from_millis(5));
    assert!(tick_to_time_span(system_tick() - start) >= TimeSpan::from_millis(5));

    let timer = TimerEvent::new(ClearMode::Auto);
    let never = Event::new(false, ClearMode::Auto);
    timer.start_periodic(TimeSpan::from_millis(2), TimeSpan::from_millis(2));
    for _ in 0..3 {
        let mut holders = [MultiWaitHolder::from(&never), MultiWaitHolder::from(&timer)];
        assert_eq!(wait_any(&mut holders), 1);
        assert!(timer.try_wait());
    }
    assert!(!never.wait_timeout(TimeSpan::from_millis(1)));
}

fn check_events_and_queues() {
    static QUEUE: MessageQueue<u32, 2> = MessageQueue::new();
    static DONE: Event = Event::new(false, ClearMode::Manual);

    let options = ThreadOptions::new("sender", PRIORITY);
    let sender = WORKERS[0].spawn(&options, || {
        for number in 0..10 {
            QUEUE.send(number);
        }
        DONE.signal();
    });
    for number in 0..10 {
        assert_eq!(QUEUE.receive(), number);
    }
    DONE.wait();
    expect_success(sender).join();

    let event = expect_success(SystemEvent::create(ClearMode::Auto, true));
    let mut holders = [MultiWaitHolder::from(&DONE), MultiWaitHolder::from(&event)];
    assert_eq!(try_wait_any(&mut holders[1..]), None);
    event.signal();
    assert_eq!(wait_any(&mut holders[1..]), 0);
    assert_eq!(wait_any(&mut holders), 0);
}

/// Writes a message with one number, and nothing that refers to memory.
fn write_message(number: u32) {
    let counts = MessageCounts {
        raw: 1,
        ..MessageCounts::default()
    };
    with_thread_local_region(|region| {
        let message = MessageBuffer::new(&region.message_buffer);
        let offset = message.set_header(MessageHeader::new(4, false, counts));
        message.set_u32(offset, number);
    });
}

fn read_message() -> u32 {
    with_thread_local_region(|region| {
        let message = MessageBuffer::new(&region.message_buffer);
        let layout = MessageLayout::new(message.header(), SpecialHeader::NONE);
        message.get_u32(layout.raw_data())
    })
}

fn check_sessions() {
    let (server, client) = expect_success(create_session(false, 0));
    let options = ThreadOptions::new("server", PRIORITY);
    let server = WORKERS[0].spawn(&options, move || {
        let mut holders = [MultiWaitHolder::for_handle(server.raw())];
        let mut reply_target = None;
        write_message(0);
        loop {
            // SAFETY: the message is valid and refers to no memory.
            #[allow(unsafe_code)]
            let result = unsafe { reply_and_receive(&mut holders, reply_target) };
            match result {
                Ok(_) => write_message(read_message() * 2),
                Err(closed) => {
                    assert_eq!(closed.error, os::SESSION_CLOSED_FOR_RECEIVE);
                    assert_eq!(closed.index, Some(0));
                    break;
                }
            }
            reply_target = Some(server.raw());
        }
    });
    let send = |number| {
        write_message(number);
        // SAFETY: the message is valid and refers to no memory.
        #[allow(unsafe_code)]
        let result = unsafe { send_sync_request(client.raw()) };
        result.map(|()| read_message())
    };
    for number in 1..100 {
        assert_eq!(send(number), Ok(number * 2));
    }
    let raw = client.raw();
    expect_success(client.close());
    expect_success(server).join();
    // SAFETY: the kernel rejects the closed handle.
    #[allow(unsafe_code)]
    let result = unsafe { send_sync_request(raw) };
    assert_eq!(result, Err(svc::INVALID_HANDLE));
}

fn check_memory_heap() {
    expect_success(set_memory_heap_size(2 * MEMORY_BLOCK_UNIT_SIZE));
    let mut first = expect_success(MemoryBlock::from_heap(MEMORY_BLOCK_UNIT_SIZE));
    let second = expect_success(MemoryBlock::from_heap(MEMORY_BLOCK_UNIT_SIZE));
    let last = first.len() - 1;
    first[last] = 0x5A;
    flush_data_cache(&first[last]);
    assert_eq!((first[last], second[0]), (0x5A, 0));
    drop(first);
    assert_eq!(set_memory_heap_size(0), Err(os::BUSY));
    drop(second);
    expect_success(set_memory_heap_size(0));
}

fn check_transfer_memory() {
    expect_success(set_memory_heap_size(MEMORY_BLOCK_UNIT_SIZE));
    let memory = expect_success(MemoryBlock::from_heap(MEMORY_BLOCK_UNIT_SIZE)).leak();
    memory[0] = 77;
    let mut lent = expect_success(TransferMemory::create(memory, MemoryPermission::NONE));
    assert_eq!(
        lent.map(MemoryPermission::READ),
        Err(os::INVALID_TRANSFER_MEMORY_STATE)
    );
    let mapped = expect_success(lent.map(MemoryPermission::NONE)).cast::<u8>();
    // SAFETY: The memory is mapped, and nothing else uses it.
    #[allow(unsafe_code)]
    let value = unsafe { mapped.read_volatile() };
    assert_eq!(value, 77);
}

fn check_standard_allocator() {
    static BLOCKS: StandardAllocator = StandardAllocator::new();
    static MEMORY: StaticMemory<0x1_0000> = StaticMemory::new();
    BLOCKS.initialize(MEMORY.take());
    let free = BLOCKS.total_free_size();
    let mut count = 0;
    for size in [0x18, 0x400, 0x2345] {
        let layout = Layout::from_size_align(size, 8).expect("a valid layout");
        for block in (0..50).map_while(|_| BLOCKS.allocate(layout)) {
            assert!(BLOCKS.size_of(block.as_ptr()) >= Some(size));
            count += 1;
        }
    }
    assert!(count > 60);
    let mut blocks = Vec::new();
    BLOCKS.for_each_block(|block, _| blocks.push(block));
    assert_eq!(blocks.len(), count);
    for block in blocks {
        // SAFETY: Nothing uses the block.
        #[allow(unsafe_code)]
        unsafe {
            BLOCKS.free(block)
        };
    }
    assert_eq!(BLOCKS.total_free_size(), free);
}

const CHECKS: [(&str, fn()); 10] = [
    ("heap", check_heap),
    ("threads", check_threads),
    ("new threads on the heap", check_new_threads_on_the_heap),
    ("thread-local storage", check_thread_local_storage),
    ("time", check_time),
    ("events and queues", check_events_and_queues),
    ("sessions", check_sessions),
    ("memory heap", check_memory_heap),
    ("transfer memory", check_transfer_memory),
    ("standard allocator", check_standard_allocator),
];

struct Example;

impl SystemModule for Example {
    /// The checks do not depend on the version, and they also run without the secure monitor of
    /// Atmosphere.
    fn target_firmware() -> TargetFirmware {
        TargetFirmware::CURRENT
    }

    fn initialize() {
        print(format_args!("started on thread {}", thread::current().id()));
    }

    fn main() {
        for (name, check) in CHECKS {
            check();
            print(format_args!("{name} ok"));
        }
        print(format_args!("all checks passed"));
    }

    fn handle_fatal_error(report: &FatalErrorContext) -> ! {
        print(format_args!(
            "crashed with {:#x}, x0 {:#x}, pc {:#x}, lr {:#x}, module {:#x}",
            report.error_desc, report.registers[0], report.pc, report.lr, report.module_base
        ));
        exit_process()
    }
}

system_module!(Example, name = "system-module");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_pass_in_the_simulation() {
        ams_svc_user::simulation::run(Example::main);
    }
}
