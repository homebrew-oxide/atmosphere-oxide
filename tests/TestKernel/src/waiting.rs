// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Everything that a thread can wait for.

use core::array;
use core::sync::atomic::Ordering::SeqCst;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};

use ams_results::svc;
use ams_svc_user::{
    ArbitrationType, Handle, SignalType, WAIT_INFINITE, arbitrate_lock, arbitrate_unlock,
    cancel_synchronization, clear_event, create_event, current_thread_handle, reset_signal,
    signal_event, signal_process_wide_key, signal_to_address, sleep_thread, thread_priority,
    wait_for_address, wait_process_wide_key, wait_synchronization,
};
use ams_test_harness::{case, check};

use crate::util::{MILLISECOND, NUM_CORES, PRIORITY, SECOND, Thread, wait_until};

/// A lock that shows its tag to the cases.
struct Lock(AtomicU32);

impl Lock {
    const fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    fn acquire(&self) {
        let own = current_thread_handle();
        loop {
            let owner = match self.0.compare_exchange(0, own.0, SeqCst, SeqCst) {
                Ok(_) => return,
                // The last owner has handed it over.
                Err(owner) if owner & !Handle::WAIT_MASK == own.0 => return,
                Err(owner) => owner,
            };
            let marked = owner | Handle::WAIT_MASK;
            let exchange = self.0.compare_exchange(owner, marked, SeqCst, SeqCst);
            if exchange.is_ok() {
                let owner = Handle(owner & !Handle::WAIT_MASK);
                check!(arbitrate_lock(owner, &self.0, own).is_ok());
            }
        }
    }

    fn release(&self) {
        let own = current_thread_handle();
        let exchange = self.0.compare_exchange(own.0, 0, SeqCst, SeqCst);
        if exchange.is_err() {
            check!(arbitrate_unlock(&self.0).is_ok());
        }
    }

    fn tag(&self) -> u32 {
        self.0.load(SeqCst)
    }
}

fn events() {
    let (writer, reader) = create_event().expect("an event");
    let (_other_writer, other) = create_event().expect("an event");
    let all = [other.raw(), reader.raw()];
    check!(wait_synchronization(&all, 0) == Err(svc::TIMED_OUT));
    check!(wait_synchronization(&all, 3 * MILLISECOND) == Err(svc::TIMED_OUT));

    let event = writer.raw();
    let thread = Thread::start(1, PRIORITY, move || {
        sleep_thread(5 * MILLISECOND);
        check!(signal_event(event).is_ok());
    });
    check!(wait_synchronization(&all, SECOND) == Ok(1));
    thread.join();
    check!(reset_signal(reader.raw()) == Ok(()));
    check!(reset_signal(reader.raw()) == Err(svc::INVALID_STATE));

    check!(signal_event(event).is_ok());
    check!(clear_event(event).is_ok());
    check!(wait_synchronization(&all, 0) == Err(svc::TIMED_OUT));

    check!(signal_event(reader.raw()) == Err(svc::INVALID_HANDLE));
    check!(wait_synchronization(&[reader.raw(), Handle(5)], 0) == Err(svc::INVALID_HANDLE));
}

fn cancelled_waits() {
    let (_writer, reader) = create_event().expect("an event");
    let own = current_thread_handle();
    let thread = Thread::start(2, PRIORITY, move || {
        sleep_thread(5 * MILLISECOND);
        check!(cancel_synchronization(own).is_ok());
    });
    check!(wait_synchronization(&[reader.raw()], SECOND) == Err(svc::CANCELLED));
    thread.join();
}

fn locks_exclude_others() {
    const NUM_ROUNDS: u64 = 2000;
    static LOCK: Lock = Lock::new();
    static TOTAL: AtomicU64 = AtomicU64::new(0);

    let threads: [_; 8] = array::from_fn(|index| {
        let priority = PRIORITY + index as i32 % 3;
        Thread::start(index % NUM_CORES, priority, || {
            for round in 0..NUM_ROUNDS {
                LOCK.acquire();
                let total = TOTAL.load(SeqCst);
                if round % 64 == 0 {
                    sleep_thread(0);
                }
                TOTAL.store(total + 1, SeqCst);
                LOCK.release();
            }
        })
    });
    threads.into_iter().for_each(Thread::join);
    check!(TOTAL.load(SeqCst) == 8 * NUM_ROUNDS);
    check!(LOCK.tag() == 0);
}

fn owners_inherit_the_priority() {
    const URGENT: i32 = 30;
    static LOCK: Lock = Lock::new();
    static HAS_LOCK: AtomicBool = AtomicBool::new(false);

    let own = current_thread_handle();
    let before = thread_priority(own);
    LOCK.acquire();
    let thread = Thread::start(2, URGENT, || {
        LOCK.acquire();
        HAS_LOCK.store(true, SeqCst);
        LOCK.release();
    });
    check!(wait_until(|| thread_priority(own) == Ok(URGENT)));
    check!(LOCK.tag() == own.0 | Handle::WAIT_MASK);
    check!(!HAS_LOCK.load(SeqCst));
    LOCK.release();
    check!(thread_priority(own) == before);
    thread.join();
    check!(HAS_LOCK.load(SeqCst));
}

fn condition_variables() {
    static LOCK: Lock = Lock::new();
    static KEY: AtomicU32 = AtomicU32::new(0);
    static NUM_WAITING: AtomicU32 = AtomicU32::new(0);
    static NUM_WOKEN: AtomicU32 = AtomicU32::new(0);

    let own = current_thread_handle();
    LOCK.acquire();
    let result = wait_process_wide_key(&LOCK.0, &KEY, own, 10 * MILLISECOND);
    check!(result == Err(svc::TIMED_OUT));
    check!(LOCK.tag() == 0);

    let threads: [_; 6] = array::from_fn(|index| {
        Thread::start(index % NUM_CORES, PRIORITY, || {
            LOCK.acquire();
            NUM_WAITING.fetch_add(1, SeqCst);
            let own = current_thread_handle();
            check!(wait_process_wide_key(&LOCK.0, &KEY, own, WAIT_INFINITE).is_ok());
            check!(LOCK.tag() & !Handle::WAIT_MASK == own.0);
            NUM_WOKEN.fetch_add(1, SeqCst);
            LOCK.release();
        })
    });
    check!(wait_until(|| NUM_WAITING.load(SeqCst) == 6));
    // The threads wait as soon as the lock is free.
    LOCK.acquire();
    signal_process_wide_key(&KEY, 1);
    LOCK.release();
    check!(wait_until(|| NUM_WOKEN.load(SeqCst) == 1));
    sleep_thread(MILLISECOND);
    check!(NUM_WOKEN.load(SeqCst) == 1);
    signal_process_wide_key(&KEY, -1);
    check!(wait_until(|| NUM_WOKEN.load(SeqCst) == 6));
    threads.into_iter().for_each(Thread::join);
}

fn address_arbiter() {
    static WORD: AtomicU32 = AtomicU32::new(5);
    static NUM_WOKEN: AtomicU32 = AtomicU32::new(0);
    const WAIT: ArbitrationType = ArbitrationType::WAIT_IF_EQUAL;
    const COUNT_DOWN: ArbitrationType = ArbitrationType::DECREMENT_AND_WAIT_IF_LESS_THAN;

    check!(wait_for_address(&WORD, WAIT, 6, WAIT_INFINITE) == Err(svc::INVALID_STATE));
    check!(wait_for_address(&WORD, WAIT, 5, 0) == Err(svc::TIMED_OUT));
    check!(wait_for_address(&WORD, COUNT_DOWN, 9, MILLISECOND) == Err(svc::TIMED_OUT));
    check!(WORD.load(SeqCst) == 4);

    let threads: [_; NUM_CORES] = array::from_fn(|core| {
        Thread::start(core, PRIORITY - 1, || {
            check!(wait_for_address(&WORD, WAIT, 4, WAIT_INFINITE).is_ok());
            NUM_WOKEN.fetch_add(1, SeqCst);
        })
    });
    let has_woken = |count| wait_until(|| NUM_WOKEN.load(SeqCst) == count);
    // Nothing tells when a thread waits.
    sleep_thread(10 * MILLISECOND);
    check!(signal_to_address(&WORD, SignalType::SIGNAL, 0, 1).is_ok());
    check!(has_woken(1));
    let kind = SignalType::SIGNAL_AND_INCREMENT_IF_EQUAL;
    check!(signal_to_address(&WORD, kind, 7, 1) == Err(svc::INVALID_STATE));
    check!(signal_to_address(&WORD, kind, 4, 1).is_ok());
    check!(WORD.load(SeqCst) == 5);
    check!(has_woken(2));
    check!(signal_to_address(&WORD, SignalType::SIGNAL, 0, -1).is_ok());
    check!(has_woken(4));
    threads.into_iter().for_each(Thread::join);
}

pub fn run() {
    case("Threads wait for events", events);
    case("Others cancel a wait", cancelled_waits);
    case("Locks exclude other threads", locks_exclude_others);
    case(
        "The owner of a lock inherits a priority",
        owners_inherit_the_priority,
    );
    case("Condition variables wake threads", condition_variables);
    case("Threads wait for the value at an address", address_arbiter);
}
