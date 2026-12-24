// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Checks that the simulated kernel follows the rules of the real one.

#![cfg(not(target_os = "horizon"))]

use std::panic::catch_unwind;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Mutex, mpsc};

use ams_svc_user::simulation::{advance, now, open_handles, run, run_shuffled};
use ams_svc_user::*;
use ams_util::TimeSpan;

struct Start {
    main: fn(&Test),
    test: &'static Test,
}

#[derive(Default)]
struct Test {
    log: Mutex<Vec<String>>,
    lock: AtomicU32,
    key: AtomicU32,
}

impl Test {
    fn new() -> &'static Self {
        Box::leak(Box::default())
    }

    fn log(&self, entry: impl Into<String>) {
        self.log.lock().unwrap().push(entry.into());
    }

    fn take_log(&self) -> String {
        std::mem::take(&mut *self.log.lock().unwrap()).join(" ")
    }

    fn spawn(&'static self, priority: i32, main: fn(&Self)) -> OwnedHandle {
        extern "C-unwind" fn entry(argument: usize) -> ! {
            let start = std::ptr::with_exposed_provenance_mut::<Start>(argument);
            // SAFETY: `spawn` leaked it for this thread.
            let start = unsafe { Box::from_raw(start) };
            (start.main)(start.test);
            // SAFETY: Nothing uses the stack any more.
            unsafe { exit_thread() }
        }
        let start = Box::into_raw(Box::new(Start { main, test: self }));
        let argument = start.expose_provenance();
        // SAFETY: The entry point takes this argument.
        let thread = unsafe { create_thread(entry, argument, std::ptr::null_mut(), priority, 0) };
        let thread = thread.unwrap();
        start_thread(thread.raw()).unwrap();
        thread
    }

    fn lock(&self) {
        let own = current_thread_handle();
        while let Err(owner) = self.lock.compare_exchange(0, own.0, SeqCst, SeqCst) {
            if owner & !Handle::WAIT_MASK == own.0 {
                break;
            }
            let _ = self
                .lock
                .compare_exchange(owner, owner | Handle::WAIT_MASK, SeqCst, SeqCst);
            arbitrate_lock(Handle(owner & !Handle::WAIT_MASK), &self.lock, own).unwrap();
        }
    }

    fn unlock(&self) {
        let own = current_thread_handle().0;
        if self.lock.compare_exchange(own, 0, SeqCst, SeqCst).is_err() {
            arbitrate_unlock(&self.lock).unwrap();
        }
    }
}

const MILLISECOND: i64 = 1_000_000;

#[test]
fn a_higher_priority_runs_at_once() {
    let test = Test::new();
    run(|| {
        let low = test.spawn(50, |test| test.log("low"));
        let high = test.spawn(10, |test| test.log("high"));
        test.log("main");
        wait_synchronization_single(low.raw(), -1).unwrap();
        wait_synchronization_single(high.raw(), 0).unwrap();
        drop((low, high));
        assert_eq!(open_handles(), 1);
    });
    assert_eq!(test.take_log(), "high main low");
}

#[test]
fn equal_priorities_take_turns() {
    let test = Test::new();
    run(|| {
        let threads = ["a", "b"].map(|_| {
            test.spawn(44, |test| {
                for _ in 0..2 {
                    test.log(format!("{:x}", current_thread_handle().0 & 0xF));
                    sleep_thread(0);
                }
            })
        });
        for thread in &threads {
            wait_synchronization_single(thread.raw(), -1).unwrap();
        }
    });
    assert_eq!(test.take_log(), "2 3 2 3");
}

#[test]
fn a_lock_goes_to_the_highest_priority() {
    let test = Test::new();
    run(|| {
        test.lock();
        let threads = [30, 20, 25, 20].map(|priority| {
            test.spawn(priority, |test| {
                test.lock();
                let handle = current_thread_handle();
                test.log(format!(
                    "{}/{:x}",
                    thread_priority(handle).unwrap(),
                    handle.0 & 0xF
                ));
                test.unlock();
            })
        });
        assert_eq!(test.take_log(), "");
        test.unlock();
        assert_eq!(test.take_log(), "20/3 20/5 25/4 30/2");
        assert_eq!(test.lock.load(SeqCst), 0);
        drop(threads);
    });
}

#[test]
fn a_key_wait_times_out_without_the_lock() {
    let test = Test::new();
    run(|| {
        test.lock();
        let own = current_thread_handle();
        let result = wait_process_wide_key(&test.lock, &test.key, own, 3 * MILLISECOND);
        assert_eq!(result, Err(ams_results::svc::TIMED_OUT));
        assert_eq!(now(), TimeSpan::from_millis(3));
        assert_eq!(test.lock.load(SeqCst), 0);
    });
}

#[test]
fn a_signaled_thread_waits_for_the_lock() {
    let test = Test::new();
    run(|| {
        let thread = test.spawn(10, |test| {
            test.lock();
            let own = current_thread_handle();
            wait_process_wide_key(&test.lock, &test.key, own, -1).unwrap();
            assert_eq!(test.lock.load(SeqCst), own.0);
            test.log("woken");
            test.unlock();
        });
        assert_eq!(test.key.load(SeqCst), 1);
        test.lock();
        signal_process_wide_key(&test.key, 1);
        assert_eq!(test.key.load(SeqCst), 0);
        test.log("signaled");
        test.unlock();
        drop(thread);
    });
    assert_eq!(test.take_log(), "signaled woken");
}

#[test]
fn nobody_sleeps_for_a_lock_of_a_thread_outside() {
    let owner = current_thread_handle();
    let tag = owner.0 | Handle::WAIT_MASK;
    let lock = AtomicU32::new(tag);
    run(|| {
        // The owner could not wake this thread.
        arbitrate_lock(owner, &lock, current_thread_handle()).unwrap();
        assert_eq!(lock.load(SeqCst), tag);
    });
}

#[test]
fn a_signaled_thread_gets_the_lock_from_a_thread_outside() {
    let test = Test::new();
    run(|| {
        let thread = test.spawn(10, |test| {
            test.lock();
            let own = current_thread_handle();
            wait_process_wide_key(&test.lock, &test.key, own, -1).unwrap();
            assert_eq!(test.lock.load(SeqCst), own.0);
            test.unlock();
        });
        let (sender, receiver) = mpsc::channel();
        let outside = std::thread::spawn(move || {
            test.lock();
            sender.send(()).unwrap();
            while test.lock.load(SeqCst) & Handle::WAIT_MASK == 0 {
                std::thread::yield_now();
            }
            test.unlock();
        });
        receiver.recv().unwrap();
        signal_process_wide_key(&test.key, 1);
        outside.join().unwrap();
        wait_synchronization_single(thread.raw(), -1).unwrap();
    });
}

#[test]
fn a_panic_takes_no_lock_from_a_thread_outside() {
    struct LockOnDrop<'a>(&'a AtomicU32, Handle);

    impl Drop for LockOnDrop<'_> {
        fn drop(&mut self) {
            arbitrate_lock(self.1, self.0, current_thread_handle()).unwrap();
        }
    }

    let owner = current_thread_handle();
    let tag = owner.0 | Handle::WAIT_MASK;
    let lock = AtomicU32::new(tag);
    run(|| {
        let result = catch_unwind(|| {
            let _lock = LockOnDrop(&lock, owner);
            panic!("unwinds");
        });
        assert!(result.is_err());
    });
    assert_eq!(lock.load(SeqCst), tag);
}

#[test]
fn the_owner_of_a_lock_must_exist() {
    const NOBODY: Handle = Handle(0x1234);
    let test = Test::new();
    run(|| {
        let thread = test.spawn(10, |test| {
            test.lock();
            let own = current_thread_handle();
            let result = wait_process_wide_key(&test.lock, &test.key, own, -1);
            assert_eq!(result, Err(ams_results::svc::INVALID_STATE));
        });
        test.lock.store(NOBODY.0, SeqCst);
        signal_process_wide_key(&test.key, 1);
        assert_eq!(test.lock.load(SeqCst), NOBODY.0 | Handle::WAIT_MASK);
        wait_synchronization_single(thread.raw(), -1).unwrap();

        let result = arbitrate_lock(NOBODY, &test.lock, current_thread_handle());
        assert_eq!(result, Err(ams_results::svc::INVALID_HANDLE));
    });
}

#[test]
fn waits_for_objects_follow_the_kernel() {
    use ams_results::svc;
    run(|| {
        let (writable, readable) = create_event().unwrap();
        let (_unused, other) = create_event().unwrap();
        let both = [other.raw(), readable.raw()];
        let own = current_thread_handle();
        assert_eq!(wait_synchronization(&both, 0), Err(svc::TIMED_OUT));

        // A cancel stays until the next wait that would block.
        cancel_synchronization(own).unwrap();
        assert_eq!(wait_synchronization(&both, 0), Err(svc::TIMED_OUT));
        signal_event(writable.raw()).unwrap();
        assert_eq!(wait_synchronization(&both, -1), Ok(1));
        reset_signal(readable.raw()).unwrap();
        assert_eq!(reset_signal(readable.raw()), Err(svc::INVALID_STATE));
        assert_eq!(wait_synchronization(&both, -1), Err(svc::CANCELLED));
        assert_eq!(wait_synchronization(&both, 7), Err(svc::TIMED_OUT));
        assert_eq!(now(), TimeSpan::from_nanos(7));

        assert_eq!(
            wait_synchronization(&[writable.raw()], 0),
            Err(svc::INVALID_HANDLE)
        );
        assert_eq!(wait_synchronization(&[own; 65], 0), Err(svc::OUT_OF_RANGE));
    });
}

#[test]
fn address_signals_change_the_value() {
    let test = Test::new();
    run(|| {
        let modify = SignalType::SIGNAL_AND_MODIFY_BY_WAITING_COUNT_IF_EQUAL;
        signal_to_address(&test.key, modify, 0, 1).unwrap();
        assert_eq!(test.key.load(SeqCst), 1);
        assert_eq!(
            signal_to_address(&test.key, modify, 0, 1),
            Err(ams_results::svc::INVALID_STATE)
        );
        let threads = [20, 20].map(|priority| {
            test.spawn(priority, |test| {
                wait_for_address(&test.key, ArbitrationType::WAIT_IF_EQUAL, 1, -1).unwrap();
                test.log(format!("{:x}", current_thread_handle().0 & 0xF));
            })
        });
        signal_to_address(&test.key, modify, 1, 1).unwrap();
        assert_eq!((test.key.load(SeqCst), &*test.take_log()), (1, "2"));
        signal_to_address(&test.key, modify, 1, 1).unwrap();
        assert_eq!((test.key.load(SeqCst), &*test.take_log()), (0, "3"));
        drop(threads);
    });
}

#[test]
fn time_ends_waits_in_the_order_of_their_deadlines() {
    let test = Test::new();
    run(|| {
        let _late = test.spawn(10, |test| {
            sleep_thread(9 * MILLISECOND);
            test.log("late");
        });
        let _early = test.spawn(44, |test| {
            sleep_thread(5 * MILLISECOND);
            test.log("early");
        });
        sleep_thread(6 * MILLISECOND);
        test.log("main");
        advance(TimeSpan::from_millis(3));
        assert_eq!(now(), TimeSpan::from_millis(9));
    });
    assert_eq!(test.take_log(), "early main late");
}

#[test]
fn the_same_seed_gives_the_same_order() {
    let order = |seed| {
        let test = Test::new();
        run_shuffled(seed, || {
            let threads = [44; 5].map(|priority| {
                test.spawn(priority, |test| {
                    for _ in 0..4 {
                        test.log(format!("{:x}", current_thread_handle().0 & 0xF));
                        sleep_thread(0);
                    }
                })
            });
            for thread in &threads {
                wait_synchronization_single(thread.raw(), -1).unwrap();
            }
        });
        test.take_log()
    };
    assert_eq!(order(1), order(1));
    assert_ne!(order(1), order(2));
}

#[test]
#[should_panic(expected = "every thread waits forever")]
fn a_deadlock_ends_the_test() {
    run(|| wait_synchronization_single(current_thread_handle(), -1).unwrap());
}

#[test]
#[should_panic(expected = "a thread failed")]
fn a_panic_of_a_thread_ends_the_test() {
    let test = Test::new();
    run(|| {
        let _thread = test.spawn(50, |_| panic!("a thread failed"));
        sleep_thread(-1);
        sleep_thread(MILLISECOND);
    });
}

#[test]
fn the_heap_has_pages() {
    run(|| {
        // SAFETY: Nothing uses the heap yet.
        let heap = unsafe { set_heap_size(HEAP_SIZE_ALIGNMENT) }.unwrap();
        let (address, page) = (heap.addr(), 0x1000);
        // SAFETY: Nothing refers to the pages.
        unsafe { set_memory_permission(heap.wrapping_add(page), page, MemoryPermission::NONE) }
            .unwrap();
        let ranges = [0, page, 2 * page].map(|offset| {
            let (info, _) = query_memory(address + offset).unwrap();
            (
                info.base_address as usize - address,
                info.size as usize,
                info.permission,
            )
        });
        let read_write = MemoryPermission::READ_WRITE;
        assert_eq!(
            ranges,
            [
                (0, page, read_write),
                (page, page, MemoryPermission::NONE),
                (2 * page, HEAP_SIZE_ALIGNMENT - 2 * page, read_write),
            ]
        );
        let (after, _) = query_memory(address + HEAP_SIZE_ALIGNMENT).unwrap();
        assert_eq!(after.state, MemoryState::FREE);
    });
}
