// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::Ordering::SeqCst;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU32};

use ams_os::{expect_success, system_tick_ordered, tick_to_time_span};
use ams_svc::{Handle, MemoryPermission, Tick, WAIT_INFINITE, YieldType};
use ams_svc_user::{
    OwnedHandle, clear_event, create_event, signal_event, sleep_thread, start_thread,
    wait_synchronization_single,
};
use ams_test_harness::{case, check};

use crate::util::{
    HIGHEST_TEST_PRIORITY, LOWEST_TEST_PRIORITY, NUM_CORES, PAGE_SIZE, ScopedHeap, close,
    create_thread, exit_thread, is_preemption_priority, raw, set_memory_permission,
};

static READ_HANDLES: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
static WRITE_HANDLES: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

static THREAD_WAIT_NS: AtomicI64 = AtomicI64::new(0);
static SHOULD_SWITCH_THREADS: AtomicBool = AtomicBool::new(false);
static SWITCHED_THREADS: AtomicBool = AtomicBool::new(false);
static CORRECT_SWITCH_THREADS: AtomicBool = AtomicBool::new(false);

fn read_handle(index: usize) -> Handle {
    Handle(READ_HANDLES[index].load(SeqCst))
}

fn write_handle(index: usize) -> Handle {
    Handle(WRITE_HANDLES[index].load(SeqCst))
}

fn wait(handle: Handle) {
    expect_success(wait_synchronization_single(handle, WAIT_INFINITE));
}

extern "C-unwind" fn higher_or_same_priority(_: usize) -> ! {
    wait(read_handle(0));
    expect_success(clear_event(read_handle(0)));
    expect_success(signal_event(write_handle(1)));

    // This may yield to the other thread.
    SWITCHED_THREADS.store(false, SeqCst);
    sleep_thread(THREAD_WAIT_NS.load(SeqCst));

    let correct = SHOULD_SWITCH_THREADS.load(SeqCst) == SWITCHED_THREADS.load(SeqCst);
    CORRECT_SWITCH_THREADS.store(correct, SeqCst);
    exit_thread()
}

extern "C-unwind" fn lower_or_same_priority(_: usize) -> ! {
    expect_success(signal_event(write_handle(0)));
    wait(read_handle(1));
    expect_success(clear_event(read_handle(1)));
    SWITCHED_THREADS.store(true, SeqCst);
    wait(read_handle(2));
    expect_success(clear_event(read_handle(2)));
    exit_thread()
}

fn run_pair(core: i32, priority: i32, lower_priority: i32, [sp_higher, sp_lower]: [usize; 2]) {
    let higher = create_thread(higher_or_same_priority, 0, sp_higher, priority, core);
    let lower = create_thread(lower_or_same_priority, 0, sp_lower, lower_priority, core);

    check!(start_thread(raw(&lower)).is_ok());
    check!(start_thread(raw(&higher)).is_ok());

    wait(raw(&higher));
    check!(close(higher));

    check!(signal_event(write_handle(2)).is_ok());

    wait(raw(&lower));
    check!(close(lower));

    check!(CORRECT_SWITCH_THREADS.load(SeqCst));
}

fn yield_same_priority(stacks: [usize; 2]) {
    for core in 0..NUM_CORES {
        for priority in HIGHEST_TEST_PRIORITY..=LOWEST_TEST_PRIORITY {
            if is_preemption_priority(core, priority) {
                break;
            }
            run_pair(core, priority, priority, stacks);
        }
    }
}

fn yield_different_priority(stacks: [usize; 2]) {
    for core in 0..NUM_CORES {
        for priority in HIGHEST_TEST_PRIORITY..LOWEST_TEST_PRIORITY {
            if is_preemption_priority(core, priority) {
                break;
            }
            run_pair(core, priority, priority + 1, stacks);
        }
    }
}

fn configure(should_switch: bool, wait_ns: i64) {
    SHOULD_SWITCH_THREADS.store(should_switch, SeqCst);
    THREAD_WAIT_NS.store(wait_ns, SeqCst);
}

/// Runs a subcase with the events and the stacks of the case.
fn yield_subcase(name: &'static str, body: impl FnOnce([usize; 2])) {
    case(name, || {
        let events: [Option<(OwnedHandle, OwnedHandle)>; 3] = core::array::from_fn(|i| {
            let event = create_event();
            check!(event.is_ok());
            let event = event.ok();
            if let Some((write, read)) = &event {
                WRITE_HANDLES[i].store(write.raw().0, SeqCst);
                READ_HANDLES[i].store(read.raw().0, SeqCst);
            }
            event
        });

        {
            let heap = ScopedHeap::new(3 * PAGE_SIZE);
            let guard = heap.address() + PAGE_SIZE;
            check!(set_memory_permission(guard, PAGE_SIZE, MemoryPermission::empty()).is_ok());
            body([heap.address() + PAGE_SIZE, heap.address() + 3 * PAGE_SIZE]);
            check!(set_memory_permission(guard, PAGE_SIZE, MemoryPermission::READ_WRITE).is_ok());
        }

        for event in events {
            let (write, read) = event.unzip();
            check!(close(read));
            check!(close(write));
        }
        for handle in READ_HANDLES.iter().chain(&WRITE_HANDLES) {
            handle.store(0, SeqCst);
        }
    });
}

fn sleeps_for_time_specified() {
    let mut ns = 1;
    while ns < 1_000_000_000 {
        let start = system_tick_ordered();
        sleep_thread(ns);
        let end = system_tick_ordered();

        check!(tick_to_time_span(Tick(end.0 - start.0)).as_nanos() >= ns);
        ns *= 2;
    }
}

pub fn run() {
    case(
        "svc::SleepThread: Thread sleeps for time specified",
        sleeps_for_time_specified,
    );

    yield_subcase(
        "svc::SleepThread: Yields do not switch to a thread of lower priority.",
        |stacks| {
            // Upstream runs both passes without migration.
            for _ in 0..2 {
                configure(false, YieldType::WITHOUT_CORE_MIGRATION.0);
                yield_different_priority(stacks);
            }
        },
    );
    yield_subcase(
        "svc::SleepThread: ToAnyThread switches to a thread of same or lower priority.",
        |stacks| {
            configure(true, YieldType::TO_ANY_THREAD.0);
            yield_same_priority(stacks);
            yield_different_priority(stacks);
        },
    );
    yield_subcase(
        "svc::SleepThread: Yield switches to another thread of same priority.",
        |stacks| {
            configure(true, YieldType::WITHOUT_CORE_MIGRATION.0);
            yield_same_priority(stacks);
            configure(true, YieldType::WITH_CORE_MIGRATION.0);
            yield_same_priority(stacks);
        },
    );
    yield_subcase(
        "svc::SleepThread: Yield with bogus timeout does not switch to another thread same priority",
        |stacks| {
            configure(false, -5);
            yield_same_priority(stacks);
        },
    );
}
