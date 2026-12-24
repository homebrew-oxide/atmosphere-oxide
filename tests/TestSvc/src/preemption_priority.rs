// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::AtomicBool;
use core::sync::atomic::Ordering::SeqCst;

use ams_svc::{MemoryPermission, WAIT_INFINITE};
use ams_svc_user::{sleep_thread, start_thread, wait_synchronization};
use ams_test_harness::{case, check};

use crate::util::{
    HIGHEST_TEST_PRIORITY, LOWEST_TEST_PRIORITY, NUM_CORES, PAGE_SIZE, PREEMPTION_TIME_NS,
    ScopedHeap, close, create_thread, exit_thread, is_preemption_priority, raw,
    set_memory_permission,
};

static SPIN: AtomicBool = AtomicBool::new(false);
static EXECUTED: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];

extern "C-unwind" fn spin(index: usize) -> ! {
    while SPIN.load(SeqCst) {
        EXECUTED[index].store(true, SeqCst);
    }
    exit_thread()
}

fn preemption() {
    let heap = ScopedHeap::new(3 * PAGE_SIZE);
    let guard = heap.address() + PAGE_SIZE;
    check!(set_memory_permission(guard, PAGE_SIZE, MemoryPermission::empty()).is_ok());
    let stack_tops = [heap.address() + PAGE_SIZE, heap.address() + 3 * PAGE_SIZE];

    for core in 0..NUM_CORES {
        for priority in HIGHEST_TEST_PRIORITY..=LOWEST_TEST_PRIORITY {
            EXECUTED.iter().for_each(|flag| flag.store(false, SeqCst));
            SPIN.store(true, SeqCst);

            let threads = [0, 1].map(|i| create_thread(spin, i, stack_tops[i], priority, core));
            for thread in &threads {
                check!(start_thread(raw(thread)).is_ok());
            }

            // Long enough that the threads have been balanced.
            sleep_thread(PREEMPTION_TIME_NS * 10);

            let [first, second] = [0, 1].map(|i| EXECUTED[i].load(SeqCst));
            if is_preemption_priority(core, priority) {
                check!(first & second);
            } else {
                check!(first ^ second);
            }

            SPIN.store(false, SeqCst);

            for thread in &threads {
                check!(wait_synchronization(&[raw(thread)], WAIT_INFINITE).is_ok());
            }
            for thread in threads {
                check!(close(thread));
            }
        }
    }

    check!(set_memory_permission(guard, PAGE_SIZE, MemoryPermission::READ_WRITE).is_ok());
}

pub fn run() {
    case(
        "The scheduler is preemptive at the preemptive priority and cooperative for all other priorities",
        preemption,
    );
}
