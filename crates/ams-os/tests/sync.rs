// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Locks on the simulated kernel, one step at a time.

mod common;

use std::sync::atomic::{
    AtomicBool, AtomicU32,
    Ordering::{Relaxed, SeqCst},
};

use ams_os::sync::{
    Barrier, BusyMutex, ConditionVariable, LightEvent, LightSemaphore, Mutex, RecursiveMutex,
    RwBusyMutex, RwLock, Semaphore, WaitStatus,
};
use ams_os::{ClearMode, thread};
use ams_svc_user::simulation::{now, run, run_shuffled};
use ams_svc_user::{THREAD_HANDLE_WORD, with_thread_local_region};
use ams_util::TimeSpan;

use common::{Log, join_all, ms, shared, spawn};

#[test]
fn mutex_goes_to_the_highest_priority() {
    run(|| {
        let log = shared(Log::new());
        let mutex = shared(Mutex::new(0));
        let guard = mutex.lock();
        assert!(mutex.is_locked_by_current_thread());
        let threads = [("low", 14), ("high", 12), ("middle", 13)].map(|(name, priority)| {
            spawn(name, priority, move || {
                assert!(mutex.try_lock().is_none());
                *mutex.lock() += 1;
                log.add(name);
            })
        });
        assert_eq!(*guard, 0);
        drop(guard);
        join_all(threads);
        assert_eq!(log.take(), ["high", "middle", "low"]);
        assert_eq!(*mutex.lock(), 3);
        assert!(!mutex.is_locked_by_current_thread());
    });
}

#[test]
#[should_panic(expected = "locked twice")]
fn mutex_notices_its_owner() {
    let mutex = Mutex::new(());
    let _guard = mutex.lock();
    let _again = mutex.lock();
}

#[test]
fn mutex_protects_in_any_order() {
    for seed in 0..50 {
        run_shuffled(seed, || {
            let count = shared(Mutex::new(0));
            let threads = [1, 2, 3, 4].map(|_| {
                spawn("counter", 16, move || {
                    for _ in 0..5 {
                        let mut guard = count.lock();
                        let old = *guard;
                        thread::yield_now();
                        *guard = old + 1;
                    }
                })
            });
            join_all(threads);
            assert_eq!(*count.lock(), 20);
        });
    }
}

#[test]
fn recursive_mutex_counts() {
    run(|| {
        let mutex = shared(RecursiveMutex::new(7));
        let first = mutex.lock();
        let second = mutex.try_lock().unwrap();
        let was_free = shared(AtomicBool::new(true));
        let look = |name| {
            spawn(name, 10, move || {
                was_free.store(mutex.try_lock().is_some(), SeqCst);
            })
            .join();
            was_free.load(SeqCst)
        };
        drop(first);
        assert!(!look("still locked"));
        assert_eq!(*second, 7);
        drop(second);
        assert!(look("free"));
    });
}

#[test]
fn condition_variable_wakes_and_times_out() {
    run(|| {
        let value = shared(Mutex::new(0));
        let changed = shared(ConditionVariable::new());
        let waiter = spawn("waiter", 10, move || {
            let mut guard = value.lock();
            changed.wait_while(&mut guard, |value| *value < 3);
            assert_eq!(now(), ms(3));
            assert!(value.is_locked_by_current_thread());
        });
        for _ in 0..3 {
            thread::sleep(ms(1));
            *value.lock() += 1;
            changed.notify_one();
        }
        waiter.join();

        let mut guard = value.lock();
        let start = now();
        assert_eq!(
            changed.wait_timeout(&mut guard, ms(5)),
            WaitStatus::TimedOut
        );
        assert!(now() - start >= ms(5) && now() - start < ms(6));
        assert!(value.is_locked_by_current_thread());
        assert_eq!(
            changed.wait_timeout(&mut guard, TimeSpan::ZERO),
            WaitStatus::TimedOut
        );
    });
}

#[test]
fn rw_lock_prefers_writers() {
    run(|| {
        let log = shared(Log::new());
        let lock = shared(RwLock::new(0));
        let first = lock.read();
        let writer = spawn("writer", 10, move || {
            *lock.write() += 1;
            log.add("writer");
        });
        assert!(lock.try_read().is_none(), "a writer waits");
        let reader = spawn("reader", 10, move || {
            assert_eq!(*lock.read(), 1);
            log.add("reader");
        });
        assert!(log.take().is_empty());
        assert!(lock.is_read_locked());
        drop(first);
        writer.join();
        reader.join();
        assert_eq!(log.take(), ["writer", "reader"]);

        let guard = lock.try_write().unwrap();
        assert!(lock.is_write_locked_by_current_thread());
        assert!(lock.try_write().is_none() && lock.try_read().is_none());
        drop(guard);
        let readers = (lock.read(), lock.try_read().unwrap());
        assert!(lock.try_write().is_none());
        drop(readers);
        assert!(lock.try_write().is_some());
    });
}

#[test]
fn rw_lock_excludes_in_any_order() {
    for seed in 0..50 {
        run_shuffled(seed, || {
            let lock = shared(RwLock::new((0, 0)));
            let writers = [1, 2].map(|_| {
                spawn("writer", 16, move || {
                    for _ in 0..4 {
                        let mut guard = lock.write();
                        guard.0 += 1;
                        thread::yield_now();
                        guard.1 += 1;
                    }
                })
            });
            let readers = [1, 2].map(|_| {
                spawn("reader", 16, move || {
                    for _ in 0..4 {
                        let guard = lock.read();
                        thread::yield_now();
                        assert_eq!(guard.0, guard.1);
                    }
                })
            });
            join_all(writers);
            join_all(readers);
            assert_eq!(*lock.read(), (8, 8));
        });
    }
}

#[test]
fn busy_locks_exclude_in_any_order() {
    for seed in 0..50 {
        run_shuffled(seed, || {
            let mutex = shared(BusyMutex::new(0));
            let lock = shared(RwBusyMutex::new((0, 0)));
            let threads = [1, 2, 3].map(|_| {
                spawn("busy", 16, move || {
                    for _ in 0..4 {
                        *mutex.lock() += 1;
                        {
                            let mut guard = lock.write();
                            guard.0 += 1;
                            thread::yield_now();
                            guard.1 += 1;
                        }
                        let guard = lock.read();
                        thread::yield_now();
                        assert_eq!(guard.0, guard.1);
                    }
                })
            });
            join_all(threads);
            assert_eq!(*mutex.lock(), 12);
            assert_eq!(*lock.read(), (12, 12));
            assert!(mutex.try_lock().is_some());
        });
    }
}

#[test]
fn semaphore_counts() {
    run(|| {
        let semaphore = shared(Semaphore::new(1, 3));
        assert!(semaphore.try_acquire());
        assert!(!semaphore.try_acquire());
        assert!(!semaphore.acquire_timeout(ms(2)));
        assert!(now() >= ms(2));

        let done = shared(AtomicU32::new(0));
        let threads = [1, 2, 3].map(|_| {
            spawn("waiter", 10, move || {
                semaphore.acquire();
                done.fetch_add(1, SeqCst);
            })
        });
        semaphore.release(1);
        assert_eq!(done.load(SeqCst), 1);
        semaphore.release(2);
        assert_eq!(done.load(SeqCst), 3);
        join_all(threads);
        assert_eq!(semaphore.count(), 0);
        semaphore.release(3);
        assert_eq!(semaphore.count(), 3);
        assert!(semaphore.acquire_timeout(TimeSpan::ZERO));
    });
}

#[test]
#[should_panic(expected = "released too often")]
fn semaphore_has_a_limit() {
    Semaphore::new(1, 1).release(1);
}

#[test]
fn light_semaphore_counts_in_any_order() {
    for seed in 0..50 {
        run_shuffled(seed, || {
            let semaphore = shared(LightSemaphore::new(0, 10));
            let threads = [1, 2, 3].map(|_| {
                spawn("waiter", 16, move || {
                    semaphore.acquire();
                    assert!(semaphore.acquire_timeout(ms(1000)));
                })
            });
            for _ in 0..3 {
                semaphore.release(2);
            }
            join_all(threads);
            assert_eq!(semaphore.count(), 0);
            assert!(!semaphore.try_acquire());
            assert!(!semaphore.acquire_timeout(ms(1)));
        });
    }
}

#[test]
fn light_event_clears_itself() {
    run(|| {
        let event = shared(LightEvent::new(true, ClearMode::Auto));
        assert!(event.try_wait());
        assert!(!event.try_wait());
        assert!(!event.wait_timeout(ms(1)));
        let count = shared(AtomicU32::new(0));
        let threads = [1, 2].map(|_| {
            spawn("waiter", 10, move || {
                event.wait();
                count.fetch_add(1, SeqCst);
            })
        });
        event.signal();
        assert_eq!(count.load(SeqCst), 1);
        event.signal();
        assert_eq!(count.load(SeqCst), 2);
        join_all(threads);
        assert!(!event.try_wait());
    });
}

#[test]
fn light_event_stays_signaled() {
    run(|| {
        let event = shared(LightEvent::new(false, ClearMode::Manual));
        let threads = [1, 2, 3].map(|_| spawn("waiter", 10, move || event.wait()));
        event.signal();
        assert!(threads.iter().all(thread::JoinHandle::try_wait));
        join_all(threads);
        assert!(event.try_wait() && event.wait_timeout(TimeSpan::ZERO));
        event.clear();
        assert!(!event.try_wait());
    });
}

#[test]
fn light_event_loses_no_signal_in_any_order() {
    for seed in 0..100 {
        run_shuffled(seed, || {
            let request = shared(LightEvent::new(false, ClearMode::Auto));
            let reply = shared(LightEvent::new(false, ClearMode::Auto));
            let server = spawn("server", 16, move || {
                for _ in 0..5 {
                    request.wait();
                    reply.signal();
                }
            });
            for _ in 0..5 {
                request.signal();
                assert!(reply.wait_timeout(ms(1000)));
            }
            server.join();
        });
    }
}

/// This runs on real cores, because the simulation never reorders memory accesses. The event has no
/// waiter, so no call reaches the kernel.
#[test]
fn light_event_is_clear_before_later_loads() {
    const ROUNDS: u32 = 500_000;
    /// Keeps values in different cache lines, or no access would overtake another.
    #[repr(align(256))]
    struct Apart<T>(T);

    let Apart(event) = &Apart(LightEvent::new(false, ClearMode::Manual));
    let Apart(has_work) = &Apart(AtomicBool::new(false));
    let Apart(round) = &Apart(AtomicU32::new(0));
    let Apart(done) = &Apart(AtomicU32::new(0));
    let mut lost = 0;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for current in 1..=ROUNDS {
                while round.load(SeqCst) != current {
                    std::hint::spin_loop();
                }
                has_work.store(true, Relaxed);
                event.signal();
                done.store(current, SeqCst);
            }
        });
        for current in 1..=ROUNDS {
            event.signal();
            has_work.store(false, Relaxed);
            round.store(current, SeqCst);
            for _ in 0..current % 32 {
                std::hint::spin_loop();
            }
            event.clear();
            let sees_work = has_work.load(Relaxed);
            while done.load(SeqCst) != current {
                std::hint::spin_loop();
            }
            if !sees_work && !event.try_wait() {
                lost += 1;
            }
        }
    });
    assert_eq!(lost, 0);
}

#[test]
fn barrier_opens_for_everybody() {
    for seed in 0..20 {
        run_shuffled(seed, || {
            let barrier = shared(Barrier::new(3));
            let arrived = shared(AtomicU32::new(0));
            let threads = [1, 2, 3].map(|_| {
                spawn("runner", 16, move || {
                    for round in 1..=3 {
                        arrived.fetch_add(1, SeqCst);
                        barrier.wait();
                        assert!(arrived.load(SeqCst) >= 3 * round);
                    }
                })
            });
            join_all(threads);
        });
    }
}

#[test]
fn threads_without_a_handle_cannot_lock() {
    fn message(lock: impl FnOnce() + Send + 'static) -> &'static str {
        let thread = std::thread::spawn(|| {
            with_thread_local_region(|region| region.user[THREAD_HANDLE_WORD].store(0, Relaxed));
            lock();
        });
        *thread.join().unwrap_err().downcast().unwrap()
    }

    // An unlocked lock and a missing handle are both zero, which must not count as a lock that the
    // thread owns already.
    static MUTEX: Mutex<()> = Mutex::new(());
    static RECURSIVE: RecursiveMutex<()> = RecursiveMutex::new(());
    let expected = "the thread has no handle";
    assert_eq!(message(|| drop(MUTEX.lock())), expected);
    assert_eq!(message(|| drop(MUTEX.try_lock())), expected);
    assert_eq!(message(|| drop(RECURSIVE.lock())), expected);
    assert_eq!(message(|| drop(RECURSIVE.try_lock())), expected);
}
