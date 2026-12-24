// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The life of threads on the simulated kernel.

mod common;

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst};

use ams_os::thread::{
    self, IdealCore, ThreadLocalSlot, ThreadOptions, ThreadStorage, ThreadStorages,
};
use ams_svc_user::simulation::{is_waiting, now, open_handles, run, run_shuffled};

use common::{Log, join_all, ms, shared, spawn};

#[test]
fn storage_is_free_after_a_join() {
    run(|| {
        let handles = open_handles();
        let storage = shared(ThreadStorage::<0x2000>::new());
        let sum = shared(AtomicU32::new(0));
        for number in 1..=5 {
            let options = ThreadOptions::new("adder", 20).on_core(IdealCore::Any);
            let thread = storage
                .create(&options, move || {
                    sum.fetch_add(number, SeqCst);
                })
                .unwrap();
            assert_eq!(&*thread.name(), "adder");
            assert_eq!(thread.priority(), 20);
            assert!(!thread.try_wait());
            thread.start();
            thread.wait();
            assert!(thread.try_wait());
            thread.join();
        }
        assert_eq!(sum.load(SeqCst), 15);
        assert_eq!(open_handles(), handles);
    });
}

#[test]
fn storage_is_free_after_a_detached_thread_ends() {
    run(|| {
        let storage = shared(ThreadStorage::<0x1000>::new());
        let options = ThreadOptions::new("detached", 20);
        let count = shared(AtomicU32::new(0));
        for _ in 0..3 {
            drop(storage.spawn(&options, move || {
                count.fetch_add(1, SeqCst);
            }));
            thread::sleep(ms(1));
        }
        assert_eq!(count.load(SeqCst), 3);
    });
}

#[test]
#[should_panic(expected = "the storage is in use")]
fn storage_belongs_to_one_thread() {
    run(|| {
        let storage = shared(ThreadStorage::<0x1000>::new());
        let options = ThreadOptions::new("sleeper", 10);
        let _thread = storage.spawn(&options, || thread::sleep(ms(10)));
        let _ = storage.spawn(&options, || {});
    });
}

#[test]
fn threads_of_a_group_run_together() {
    run(|| {
        assert_eq!(size_of::<ThreadStorages<3, 0x2000>>(), 0x7000);
        let storages = shared(ThreadStorages::<3, 0x2000>::new());
        let options = ThreadOptions::new("member", 20);
        let sum = shared(AtomicU32::new(0));
        for _ in 0..2 {
            let threads = storages.slots().zip(1..).map(|(slot, number)| {
                let thread = slot.spawn(&options, move || {
                    thread::sleep(ms(1));
                    sum.fetch_add(number, SeqCst);
                });
                thread.unwrap()
            });
            join_all(threads.collect::<Vec<_>>());
        }
        assert_eq!(sum.load(SeqCst), 12);
    });
}

#[test]
fn closure_is_dropped_exactly_once() {
    run(|| {
        let value = std::sync::Arc::new(());
        let big = [7_u8; 1000];
        let copy = value.clone();
        spawn("runs", 20, move || {
            assert_eq!(big, [7; 1000]);
            drop(copy);
        })
        .join();
        assert_eq!(std::sync::Arc::strong_count(&value), 1);

        let storage = shared(ThreadStorage::<0x1000>::new());
        let copy = value.clone();
        let options = ThreadOptions::new("never runs", 20);
        let thread = storage.create(&options, move || {
            let _copy = copy;
            unreachable!();
        });
        assert_eq!(std::sync::Arc::strong_count(&value), 2);
        drop(thread);
        assert_eq!(std::sync::Arc::strong_count(&value), 1);
    });
}

#[test]
fn closure_keeps_its_alignment() {
    #[derive(Clone, Copy)]
    #[repr(align(256))]
    struct Aligned(u8);

    run(|| {
        let value = Aligned(3);
        spawn("aligned", 10, move || {
            let value = std::hint::black_box(&value);
            assert_eq!(std::ptr::from_ref(value).addr() % 256, 0);
            assert_eq!(value.0, 3);
        })
        .join();
    });
}

#[test]
fn thread_knows_itself() {
    run(|| {
        let main = thread::current();
        assert_eq!(&*main.name(), "MainThread");
        let id = shared(AtomicUsize::new(0));
        let worker = spawn("Worker", 11, move || {
            let current = thread::current();
            assert_eq!(&*current.name(), "Worker");
            current.set_name("A name that is much longer than the thirty-one bytes");
            assert_eq!(&*current.name(), "A name that is much longer than");
            current.set_name("äöüäöüäöüäöüäöüä");
            assert_eq!(&*current.name(), "äöüäöüäöüäöüäöü");
            assert_eq!(current.set_ipc_inline_context(5), 0);
            assert_eq!(current.ipc_inline_context(), 5);
            id.store(current.id() as usize, SeqCst);
        });
        assert_eq!(id.load(SeqCst) as u64, worker.id());
        assert_eq!(main.ipc_inline_context(), 0);
        worker.join();
    });
}

#[test]
fn priority_changes_the_order() {
    run(|| {
        let log = shared(Log::new());
        let threads = ["first", "second"].map(|name| {
            spawn(name, 20, move || {
                thread::sleep(ms(1));
                log.add(name);
            })
        });
        assert_eq!(threads[1].set_priority(19), 20);
        assert_eq!(threads[1].priority(), 19);
        assert_eq!(threads[1].current_priority(), 19);
        thread::sleep(ms(5));
        assert_eq!(log.take(), ["second", "first"]);
        join_all(threads);
    });
}

#[test]
fn suspended_thread_does_not_run() {
    run(|| {
        let worker = spawn("worker", 10, || thread::sleep(ms(1)));
        assert!(is_waiting(worker.handle()));
        assert_eq!(worker.suspend(), 0);
        assert_eq!(worker.suspend(), 1);
        thread::sleep(ms(5));
        assert!(!worker.try_wait());
        assert_eq!(worker.resume(), 2);
        thread::sleep(ms(5));
        assert!(!worker.try_wait());
        assert_eq!(worker.suspend_count(), 1);
        assert_eq!(worker.resume(), 1);
        assert_eq!(worker.resume(), 0);
        worker.join();
        assert!(now() < ms(12));
    });
}

#[test]
fn slots_belong_to_threads() {
    static DESTROYED: AtomicUsize = AtomicUsize::new(0);

    for seed in 0..20 {
        run_shuffled(seed, || {
            DESTROYED.store(0, SeqCst);
            let destructor = |value| {
                DESTROYED.fetch_add(value, SeqCst);
            };
            let slot = shared(ThreadLocalSlot::new(Some(destructor)).unwrap());
            slot.set(1000);
            let threads = [1, 20, 300].map(|value| {
                spawn("owner", 16, move || {
                    assert_eq!(slot.get(), 0);
                    slot.set(value);
                    thread::yield_now();
                    assert_eq!(slot.get(), value);
                })
            });
            join_all(threads);
            assert_eq!(slot.get(), 1000);
            assert_eq!(DESTROYED.load(SeqCst), 321);
        });
    }
}

#[test]
fn slot_forgets_values_of_its_last_owner() {
    run(|| {
        let first = ThreadLocalSlot::new(None).unwrap();
        first.set(5);
        drop(first);
        // One of these gets the same place again.
        let slots: Vec<_> = std::iter::from_fn(|| ThreadLocalSlot::new(None).ok()).collect();
        assert!(!slots.is_empty());
        assert!(slots.iter().all(|slot| slot.get() == 0));
        let error = ThreadLocalSlot::new(None).unwrap_err();
        assert_eq!(error, ams_results::os::OUT_OF_RESOURCE);
    });
}
