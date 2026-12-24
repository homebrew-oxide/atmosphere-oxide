// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Checks system events: two threads signal and wait for events in one process and between
//! processes, one at a time and several at once. The last line is `TestOsEvents: ok`. A condition
//! that does not hold ends the program, because the threads cannot go on together after it.

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

extern crate alloc;

use alloc::sync::Arc;
use core::sync::atomic::AtomicI32;
use core::sync::atomic::Ordering::SeqCst;

use ams_os::thread::{self, ThreadOptions, ThreadStorage};
use ams_os::{
    ClearMode, Event, MultiWaitHolder, SystemEvent, expect_success, try_wait_any, wait_any,
    wait_any_timeout,
};
use ams_test_harness::{Runner, TestProgram, case, finish, print, require};
use ams_util::TimeSpan;

#[cfg(target_os = "horizon")]
#[global_allocator]
static HEAP: ams_mem::StaticHeap<0x1000> = ams_mem::StaticHeap::new();

static READER: ThreadStorage<0x4000> = ThreadStorage::new();
static WRITER: ThreadStorage<0x4000> = ThreadStorage::new();

const COUNT: usize = 4;

const NOW: TimeSpan = TimeSpan::from_millis(0);
const SOON: TimeSpan = TimeSpan::from_millis(2);

struct InterThreadSync {
    reader_state: AtomicI32,
    writer_state: AtomicI32,
    writer_ready_event: Event,
    reader_ready_event: Event,
    /// Manual clear, manual clear between processes, auto clear, auto clear between processes.
    system_events: [SystemEvent; COUNT],
}

fn is_manual_clear(index: usize) -> bool {
    index < 2
}

impl InterThreadSync {
    fn new() -> Self {
        let event =
            |mode, is_inter_process| expect_success(SystemEvent::create(mode, is_inter_process));
        Self {
            reader_state: AtomicI32::new(0),
            writer_state: AtomicI32::new(0),
            writer_ready_event: Event::new(false, ClearMode::Auto),
            reader_ready_event: Event::new(false, ClearMode::Auto),
            system_events: [
                event(ClearMode::Manual, false),
                event(ClearMode::Manual, true),
                event(ClearMode::Auto, false),
                event(ClearMode::Auto, true),
            ],
        }
    }

    fn wait_for_reader(&self, state: i32) {
        self.reader_ready_event.wait();
        require!(self.reader_state.load(SeqCst) == state);
    }

    fn wait_for_writer(&self, state: i32) {
        self.writer_ready_event.wait();
        require!(self.writer_state.load(SeqCst) == state);
    }

    fn reader_done(&self, state: i32) {
        self.reader_state.store(state, SeqCst);
        self.reader_ready_event.signal();
    }

    fn try_wait(&self, index: usize) -> bool {
        self.system_events[index].try_wait()
    }
}

fn writer(sync: &InterThreadSync) {
    sync.wait_for_reader(1);

    // One pass for each way to receive the signals.
    for state in 1..=8 {
        for event in &sync.system_events {
            event.signal();

            sync.writer_state.store(state, SeqCst);
            sync.writer_ready_event.signal();

            sync.wait_for_reader(state);
        }
    }

    // The reader can receive without a handshake.
    for event in &sync.system_events {
        event.signal();
        sync.writer_state.store(9, SeqCst);
    }

    sync.wait_for_reader(9);
}

/// Receives each signal with `wait` on the event alone.
fn receive_one(sync: &InterThreadSync, state: i32, wait: impl Fn(&SystemEvent) -> bool) {
    for i in 0..COUNT {
        sync.wait_for_writer(state);

        for (n, event) in sync.system_events.iter().enumerate() {
            if i == n {
                require!(wait(event));
                if is_manual_clear(n) {
                    require!(wait(event));
                    event.clear();
                }
                require!(!wait(event));
            } else {
                require!(!wait(event));
            }
        }

        sync.reader_done(state);
    }
}

/// Receives each signal with `wait` on all events at once.
fn receive_any(
    sync: &InterThreadSync,
    state: i32,
    holders: &mut [MultiWaitHolder<'_>],
    wait: impl Fn(&mut [MultiWaitHolder<'_>]) -> Option<usize>,
) {
    for i in 0..COUNT {
        sync.wait_for_writer(state);

        require!(wait(holders) == Some(i));

        for (n, event) in sync.system_events.iter().enumerate() {
            require!(event.try_wait() == (i == n));
            event.clear();
            require!(!event.try_wait());
        }

        sync.reader_done(state);
    }
}

fn reader(sync: &InterThreadSync) {
    let mut holders = sync.system_events.each_ref().map(MultiWaitHolder::from);

    case("all events are non-signaled at first", || {
        for event in &sync.system_events {
            require!(!event.try_wait());
            require!(!event.wait_timeout(NOW));
            require!(!event.wait_timeout(SOON));
        }

        require!(try_wait_any(&mut holders).is_none());
        require!(wait_any_timeout(&mut holders, TimeSpan::from_nanos(0)).is_none());
        require!(wait_any_timeout(&mut holders, TimeSpan::from_nanos(2)).is_none());
    });

    sync.reader_done(1);

    case("signal on each event (TryWait)", || {
        receive_one(sync, 1, SystemEvent::try_wait);
    });
    case("signal on each event (TimedWait 0)", || {
        receive_one(sync, 2, |event| event.wait_timeout(NOW));
    });
    case("signal on each event (TimedWait 2)", || {
        receive_one(sync, 3, |event| event.wait_timeout(SOON));
    });
    case("signal on each event (Wait)", || {
        for i in 0..COUNT {
            sync.wait_for_writer(4);

            for (n, event) in sync.system_events.iter().enumerate() {
                if i == n {
                    event.wait();
                    if is_manual_clear(n) {
                        require!(event.try_wait());
                        event.wait();
                        event.clear();
                    }
                    require!(!event.try_wait());
                } else {
                    require!(!event.try_wait());
                }
            }

            sync.reader_done(4);
        }
    });
    case("signal on each event (TryWaitAny)", || {
        receive_any(sync, 5, &mut holders, try_wait_any);
    });
    case("signal on each event (TimedWaitAny 0)", || {
        receive_any(sync, 6, &mut holders, |holders| {
            wait_any_timeout(holders, NOW)
        });
    });
    case("signal on each event (TimedWaitAny 2)", || {
        receive_any(sync, 7, &mut holders, |holders| {
            wait_any_timeout(holders, SOON)
        });
    });
    case("signal on each event (WaitAny)", || {
        receive_any(sync, 8, &mut holders, |holders| Some(wait_any(holders)));
    });
    case("wait-any signals without sync", || {
        for _ in 0..COUNT {
            let n = wait_any(&mut holders);
            require!(n < COUNT);

            require!(sync.try_wait(n));
            sync.system_events[n].clear();
            require!(!sync.try_wait(n));
        }

        require!(try_wait_any(&mut holders).is_none());
    });

    sync.reader_done(9);
}

struct TestOsEvents;

impl TestProgram for TestOsEvents {
    fn main() {
        print(format_args!("Doing OS Event tests!"));
        let sync = Arc::new(InterThreadSync::new());

        let reader_sync = sync.clone();
        let options = ThreadOptions::new("ReaderThread", thread::DEFAULT_PRIORITY);
        let reader_thread = expect_success(READER.create(&options, move || reader(&reader_sync)));
        let options = ThreadOptions::new("WriterThread", thread::DEFAULT_PRIORITY);
        let writer_thread = expect_success(WRITER.create(&options, move || writer(&sync)));

        reader_thread.start();
        writer_thread.start();

        reader_thread.wait();
        writer_thread.wait();

        reader_thread.join();
        writer_thread.join();

        print(format_args!("All tests completed!"));
        finish("TestOsEvents");
    }
}

ams_runtime::system_module!(Runner<TestOsEvents>, name = "TestOsEvents");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_in_the_simulation() {
        ams_svc_user::simulation::run(TestOsEvents::main);
    }
}
