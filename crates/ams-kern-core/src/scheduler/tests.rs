// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Every test runs the kernel step by step: a thread takes the lock, does one
//! operation and releases the lock, and each core then runs what it was told.

use std::collections::HashMap;

use ams_results::svc;
use ams_svc::{ArbitrationType, Handle, SignalType, ThreadActivity, YieldType};
use ams_util::TinyMt;

use super::*;
use crate::arena::leak_slots;

const LOCK: u64 = 0x1000;
const KEY: u64 = 0x2000;

struct Machine {
    scheduler: Scheduler,
    cores: &'static [CoreStatus; NUM_CORES],
    idle: [ThreadKey; NUM_CORES],
    now: i64,
    next_slot: usize,
}

impl Machine {
    fn new() -> Self {
        const THREADS: usize = 64;
        let storage = Storage {
            threads: leak_slots(THREADS),
            wait_nodes: Vec::leak(vec![WaitNodes::EMPTY; THREADS]),
            locks: leak_slots(THREADS),
            processes: leak_slots(4),
            objects: leak_slots(THREADS + 16),
        };
        let cores: &'static _ = Box::leak(Box::new([const { CoreStatus::new() }; NUM_CORES]));
        let mut scheduler = Scheduler::new(storage, cores, 0x1234);
        let idle = core::array::from_fn(|core| {
            let key = scheduler
                .add_running_thread(core, parameters(None, Priority::IDLE, core))
                .unwrap();
            cores[core].switch_to(key, None);
            key
        });
        Self {
            scheduler,
            cores,
            idle,
            now: 1,
            next_slot: NUM_CORES,
        }
    }

    fn process(&mut self) -> ProcessKey {
        let status = Box::leak(Box::new(ProcessStatus::new()));
        let slot = self.scheduler.processes.iter().count();
        self.scheduler
            .add_process(slot, status, Priority::new(20).unwrap())
            .unwrap()
    }

    /// Adds a thread and starts it.
    fn thread(&mut self, process: Option<ProcessKey>, priority: i32, core: usize) -> ThreadKey {
        let priority = Priority::new(priority).unwrap();
        let slot = self.next_slot;
        self.next_slot += 1;
        let thread = self
            .scheduler
            .add_thread(slot, parameters(process, priority, core))
            .unwrap();
        self.with(self.idle[0], |s| {
            assert_eq!(s.start_thread(thread), Ok(Progress::Done));
        });
        thread
    }

    /// Runs one step of a thread that has the lock.
    fn with<R>(&mut self, current: ThreadKey, step: impl FnOnce(&mut Scheduler) -> R) -> R {
        self.now += 1;
        self.scheduler.set_current(Some(current));
        let result = step(&mut self.scheduler);
        let now = self.now;
        self.scheduler.update(|| now);
        self.scheduler.set_current(None);
        self.check();
        for core in CoreId::all() {
            let status = &self.cores[core.index()];
            if status.needs_scheduling() {
                let next = status.take_next().unwrap_or(self.idle[core.index()]);
                self.status(next).set_current_core(core);
                status.switch_to(next, None);
            }
        }
        result
    }

    fn status(&self, thread: ThreadKey) -> &'static ThreadStatus {
        self.scheduler.threads.get(thread).unwrap().status
    }

    fn running(&self, core: usize) -> Option<ThreadKey> {
        self.cores[core]
            .current_thread()
            .filter(|&thread| thread != self.idle[core])
    }

    fn all_running(&self) -> [Option<ThreadKey>; NUM_CORES] {
        core::array::from_fn(|core| self.running(core))
    }

    fn result(&self, thread: ThreadKey) -> Result {
        assert_ne!(self.status(thread).state(), RunState::Waiting);
        self.status(thread).wait_result()
    }

    fn is_waiting(&self, thread: ThreadKey) -> bool {
        self.status(thread).state() == RunState::Waiting
    }

    /// Checks what always has to be true when the lock is free.
    fn check(&self) {
        let s = &self.scheduler;
        let mut kernel_waiters = HashMap::new();
        for (key, thread) in s.threads.iter() {
            let index = key.position();
            let inherited = s.held_locks(index).flat_map(|lock| {
                s.threads
                    .iter()
                    .filter(move |(_, waiter)| waiter.waiting_lock == lock.into())
                    .map(|(_, waiter)| waiter.priority)
            });
            if thread.priority != Priority::IDLE {
                let expected = inherited.fold(thread.base_priority, Ord::min);
                assert_eq!(thread.priority, expected, "wrong priority of {key:?}");
            }
            if let Some(lock) = thread.waiting_lock.get()
                && matches!(thread.lock_key, LockKey::Kernel(_))
            {
                *kernel_waiters.entry(s.locks.at(lock).owner()).or_insert(0) += 1;
            }
            let is_waiting = thread.raw_state.state() == RunState::Waiting;
            assert_eq!(thread.wait != Wait::None, is_waiting);
            assert!(is_waiting || (!thread.is_queued && thread.timer.is_none()));
            assert_eq!(thread.status.raw_state.load(Relaxed), thread.raw_state.0);
        }
        for (key, thread) in s.threads.iter() {
            let expected = kernel_waiters.get(&key.position()).copied().unwrap_or(0);
            assert_eq!(thread.kernel_waiters, expected);
        }
        for core in CoreId::all() {
            let mut previous = None;
            let mut next = s.queue.scheduled_front(core);
            while let Some(index) = next {
                let thread = s.threads.at(index);
                assert_eq!(thread.raw_state, RawState::RUNNABLE);
                assert_eq!(thread.core, Some(core));
                assert!(thread.status.is_active_on(core));
                assert!(previous <= Some(thread.priority));
                previous = Some(thread.priority);
                next = s.queue.scheduled_next(&s.threads, core, index);
            }
        }
    }
}

fn parameters(process: Option<ProcessKey>, priority: Priority, core: usize) -> ThreadParameters {
    let status = ThreadStatus::new(CoreId::from_virtual(core).unwrap());
    ThreadParameters {
        status: Box::leak(Box::new(status)),
        process,
        priority,
        virtual_core: core,
    }
}

/// The memory and the handles of a process.
#[derive(Default)]
struct User {
    words: HashMap<u64, u32>,
    threads: HashMap<u32, ThreadKey>,
}

impl User {
    fn new(words: &[(u64, u32)], threads: &[(u32, ThreadKey)]) -> Self {
        Self {
            words: words.iter().copied().collect(),
            threads: threads.iter().copied().collect(),
        }
    }

    fn update(&mut self, address: u64, new: impl FnOnce(u32) -> u32) -> Option<u32> {
        let word = self.words.get_mut(&address)?;
        Some(core::mem::replace(word, new(*word)))
    }
}

impl UserMemory for User {
    fn read_u32(&mut self, address: u64) -> Option<u32> {
        self.words.get(&address).copied()
    }

    fn read_u64(&mut self, address: u64) -> Option<u64> {
        let low = self.read_u32(address)?;
        Some(u64::from(low) | u64::from(self.read_u32(address + 4)?) << 32)
    }

    fn write_u32(&mut self, address: u64, value: u32) -> Option<()> {
        self.update(address, |_| value).map(drop)
    }

    fn update_lock(&mut self, address: u64, if_zero: u32, mask: u32) -> Option<u32> {
        self.update(address, |old| if old == 0 { if_zero } else { old | mask })
    }

    fn decrement_if_less(&mut self, address: u64, limit: i32) -> Option<i32> {
        let old = self.update(address, |old| {
            if (old as i32) < limit {
                old.wrapping_sub(1)
            } else {
                old
            }
        })?;
        Some(old as i32)
    }

    fn update_if_equal(&mut self, address: u64, expected: i32, new: i32) -> Option<i32> {
        let old = self.update(address, |old| {
            if old as i32 == expected {
                new as u32
            } else {
                old
            }
        })?;
        Some(old as i32)
    }

    fn thread(&mut self, handle: Handle) -> Option<ThreadKey> {
        self.threads.get(&handle.0).copied()
    }
}

#[test]
fn the_most_important_thread_runs() {
    let mut m = Machine::new();
    let low = m.thread(None, 50, 0);
    assert_eq!(m.running(0), Some(low));
    let high = m.thread(None, 10, 0);
    let other = m.thread(None, 60, 1);
    assert_eq!(m.all_running(), [Some(high), Some(other), None, None]);

    let _ = m.with(high, |s| s.sleep(Timeout::Forever));
    assert_eq!(m.running(0), Some(low));
    m.with(other, |s| {
        s.set_base_priority(low, Priority::new(5).unwrap())
    });
    assert_eq!(m.scheduler.priority(low).value(), 5);
}

#[test]
fn idle_cores_take_over_threads() {
    let mut m = Machine::new();
    let a = m.thread(None, 30, 0);
    let b = m.thread(None, 40, 0);
    m.with(a, |s| s.set_core_mask(b, 0, 0b0011).unwrap());
    // Core 1 has nothing to do, and b waits behind a.
    assert_eq!(m.all_running(), [Some(a), Some(b), None, None]);

    // Now a is the only candidate for core 2, but core 0 would become idle.
    m.with(a, |s| s.set_core_mask(a, 0, 0b0101).unwrap());
    assert_eq!(m.all_running(), [Some(a), Some(b), None, None]);
    let c = m.thread(None, 50, 0);
    assert_eq!(m.all_running(), [Some(c), Some(b), Some(a), None]);
}

#[test]
fn very_important_threads_block_migration() {
    let mut m = Machine::new();
    let first = m.thread(None, 1, 0);
    let second = m.thread(None, 30, 0);
    m.with(first, |s| s.set_core_mask(second, 0, 0b0011).unwrap());
    assert_eq!(m.all_running(), [Some(first), None, None, None]);
}

#[test]
fn losing_the_core_moves_a_thread() {
    let mut m = Machine::new();
    let a = m.thread(None, 30, 0);
    let affinity = m.with(a, |s| s.set_core_mask(a, 2, 0b1100).unwrap());
    assert_eq!(m.all_running(), [None, None, Some(a), None]);
    assert_eq!(m.scheduler.core_mask(a), (2, 0b1100));
    let done = m.with(m.idle[0], |s| s.wait_migrated(a, affinity));
    assert_eq!(done, Ok(Progress::Done));

    // Without an ideal core, the last one of the mask is used.
    m.with(a, |s| s.set_core_mask(a, -1, 0b0011).unwrap());
    assert_eq!(m.running(1), Some(a));
    // There is no ideal core to keep.
    let error = m.with(a, |s| s.set_core_mask(a, -3, 0b0011));
    assert_eq!(error, Err(svc::INVALID_COMBINATION));
    let error = m.with(a, |s| {
        s.set_core_mask(a, 1, 0b0011).unwrap();
        s.set_core_mask(a, -3, 0b0001)
    });
    assert_eq!(error, Err(svc::INVALID_COMBINATION));
}

#[test]
fn yields_rotate_equal_threads() {
    let mut m = Machine::new();
    let process = m.process();
    let a = m.thread(Some(process), 30, 0);
    let b = m.thread(Some(process), 30, 0);
    let status = m.scheduler.processes.get(process).unwrap().status;
    assert_eq!(m.running(0), Some(a));
    m.with(a, |s| {
        s.yield_current_thread(YieldType::WITHOUT_CORE_MIGRATION)
    });
    assert_eq!(m.running(0), Some(b));
    assert!(!m.status(b).is_yield_useless(status));

    let _ = m.with(a, |s| {
        s.set_current(Some(a));
        s.sleep(Timeout::Forever)
    });
    m.with(b, |s| {
        s.yield_current_thread(YieldType::WITHOUT_CORE_MIGRATION)
    });
    assert_eq!(m.running(0), Some(b));
    assert!(m.status(b).is_yield_useless(status));
    let _c = m.thread(Some(process), 31, 0);
    assert!(!m.status(b).is_yield_useless(status));
}

#[test]
fn yields_can_pull_threads_from_other_cores() {
    let mut m = Machine::new();
    let process = m.process();
    let a = m.thread(Some(process), 30, 0);
    let front = m.thread(Some(process), 20, 1);
    let behind = m.thread(Some(process), 30, 1);
    m.with(a, |s| s.set_core_mask(behind, 1, 0b0011).unwrap());
    assert_eq!(m.all_running(), [Some(a), Some(front), None, None]);
    m.with(a, |s| {
        s.yield_current_thread(YieldType::WITH_CORE_MIGRATION)
    });
    assert_eq!(m.all_running(), [Some(behind), Some(front), None, None]);
}

#[test]
fn yields_to_any_thread_leave_the_core() {
    let mut m = Machine::new();
    let process = m.process();
    let a = m.thread(Some(process), 30, 0);
    let b = m.thread(Some(process), 63, 0);
    m.with(a, |s| s.yield_current_thread(YieldType::TO_ANY_THREAD));
    assert_eq!(m.running(0), Some(b));
    let _ = m.with(b, |s| s.sleep(Timeout::Forever));
    assert_eq!(m.running(0), Some(a), "an idle core takes the thread back");
}

#[test]
fn preemption_rotates_a_priority() {
    let mut m = Machine::new();
    let a = m.thread(None, 59, 0);
    let b = m.thread(None, 59, 0);
    let priority = Priority::new(59).unwrap();
    for expected in [b, a, b] {
        m.with(m.idle[3], |s| s.rotate_queue(CoreId::FIRST, priority));
        assert_eq!(m.running(0), Some(expected));
    }
}

#[test]
fn owners_inherit_priorities_through_chains() {
    let mut m = Machine::new();
    let process = m.process();
    let threads = [60, 50, 40, 10].map(|priority| m.thread(Some(process), priority, 0));
    let [a, b, c, d] = threads;
    let handles: Vec<_> = (1..).zip(threads).collect();
    let mut user = User::new(&[(LOCK, 1), (LOCK + 4, 2), (LOCK + 8, 2)], &handles);
    let mut lock = |m: &mut Machine, thread, owner: u32, address| {
        user.words
            .insert(address, owner | Handle::WAIT_MASK)
            .unwrap();
        let handle = Handle(owner);
        let parked = m.with(thread, |s| s.lock_address(&mut user, handle, address, 99));
        assert_eq!(parked, Ok(Waiting::Parked));
    };
    lock(&mut m, b, 1, LOCK);
    lock(&mut m, c, 2, LOCK + 4);
    let priority = |m: &Machine, thread| m.scheduler.priority(thread).value();
    assert_eq!([a, b].map(|thread| priority(&m, thread)), [40, 40]);
    lock(&mut m, d, 2, LOCK + 8);
    assert_eq!([a, b].map(|thread| priority(&m, thread)), [10, 10]);
    assert_eq!(m.scheduler.lock_owner(b), Some(a));
    assert_eq!(m.running(0), Some(a));

    // Losing one waiter falls back to the next one.
    m.with(m.idle[1], |s| s.request_terminate(d));
    assert_eq!(m.result(d), Err(svc::TERMINATION_REQUESTED));
    assert_eq!([a, b].map(|thread| priority(&m, thread)), [40, 40]);
    m.with(m.idle[1], |s| {
        s.set_base_priority(c, Priority::new(55).unwrap());
    });
    assert_eq!([a, b, c].map(|thread| priority(&m, thread)), [50, 50, 55]);
}

#[test]
fn user_locks_pass_to_the_most_important_waiter() {
    let mut m = Machine::new();
    let process = m.process();
    let owner = m.thread(Some(process), 30, 0);
    let first = m.thread(Some(process), 40, 1);
    let second = m.thread(Some(process), 35, 1);
    let third = m.thread(Some(process), 40, 1);
    let mut user = User::new(&[(LOCK, 7 | Handle::WAIT_MASK)], &[(7, owner)]);
    for (thread, tag) in [(first, 1), (second, 2), (third, 3)] {
        let parked = m.with(thread, |s| s.lock_address(&mut user, Handle(7), LOCK, tag));
        assert_eq!(parked, Ok(Waiting::Parked));
    }
    let mut owner = owner;
    for (next, word) in [
        (second, 2 | Handle::WAIT_MASK),
        (first, 1 | Handle::WAIT_MASK),
        (third, 3),
    ] {
        m.with(owner, |s| s.unlock_address(&mut user, LOCK).unwrap());
        assert_eq!(user.words[&LOCK], word);
        assert_eq!(m.result(next), Ok(()));
        owner = next;
    }
    m.with(owner, |s| s.unlock_address(&mut user, LOCK).unwrap());
    assert_eq!(user.words[&LOCK], 0);
    assert_eq!(m.scheduler.locks.len(), 0);
}

#[test]
fn user_locks_check_the_word_and_the_owner() {
    let mut m = Machine::new();
    let process = m.process();
    let a = m.thread(Some(process), 30, 0);
    let mut user = User::new(&[(LOCK, 5)], &[]);
    let mut lock = |m: &mut Machine, owner, address| {
        m.with(a, |s| s.lock_address(&mut user, Handle(owner), address, 1))
    };
    assert_eq!(lock(&mut m, 6, LOCK), Ok(Waiting::Done));
    assert_eq!(lock(&mut m, 5, LOCK), Ok(Waiting::Done));
    assert_eq!(lock(&mut m, 5, 0), Err(svc::INVALID_CURRENT_MEMORY));
    user.words.insert(LOCK, 5 | Handle::WAIT_MASK);
    let result = m.with(a, |s| s.lock_address(&mut user, Handle(5), LOCK, 1));
    assert_eq!(result, Err(svc::INVALID_HANDLE));
    assert_eq!(
        m.with(a, |s| s.unlock_address(&mut user, 0)),
        Err(svc::INVALID_CURRENT_MEMORY)
    );
}

#[test]
fn light_locks_are_passed_on() {
    let mut m = Machine::new();
    let low = m.thread(None, 60, 0);
    let high = m.thread(None, 20, 1);
    let lock = LightLock::new();
    lock.try_lock(low).unwrap();
    assert!(lock.is_locked_by(low));

    let seen = lock.try_lock(high).unwrap_err();
    assert!(!lock.try_unlock(low));
    let parked = m.with(high, |s| s.wait_light_lock(&lock, seen));
    assert_eq!(parked, Waiting::Parked);
    assert_eq!(m.scheduler.priority(low).value(), 20);

    // Neither a request to terminate nor one to pause ends this wait.
    m.with(m.idle[2], |s| s.request_terminate(high));
    assert!(m.is_waiting(high));
    m.with(low, |s| s.release_light_lock(&lock));
    assert!(lock.is_locked_by(high) && !m.is_waiting(high));
    assert_eq!(m.scheduler.priority(low).value(), 60);
    assert!(lock.try_unlock(high));

    // The owner can release the lock before the other thread waits.
    lock.try_lock(low).unwrap();
    let seen = lock.try_lock(high).unwrap_err();
    m.with(low, |s| s.release_light_lock(&lock));
    let parked = m.with(high, |s| s.wait_light_lock(&lock, seen));
    assert_eq!(parked, Waiting::Done);
    assert!(!lock.is_locked());
}

#[test]
fn paused_threads_first_release_locks_of_the_kernel() {
    let mut m = Machine::new();
    let owner = m.thread(None, 40, 0);
    let waiter = m.thread(None, 30, 1);
    let lock = LightLock::new();
    lock.try_lock(owner).unwrap();
    m.with(waiter, |s| s.set_activity(owner, ThreadActivity::PAUSED))
        .unwrap();
    assert_eq!(m.running(0), None);
    let paused = m.with(waiter, |s| s.wait_paused(owner));
    assert_eq!(paused, Ok(Progress::Done));

    let seen = lock.try_lock(waiter).unwrap_err();
    let _ = m.with(waiter, |s| s.wait_light_lock(&lock, seen));
    assert_eq!(m.running(0), Some(owner), "the lock is needed");
    m.with(owner, |s| s.release_light_lock(&lock));
    assert_eq!(m.all_running(), [None, Some(waiter), None, None]);

    let again = m.with(waiter, |s| s.set_activity(owner, ThreadActivity::PAUSED));
    assert_eq!(again, Err(svc::INVALID_STATE));
    m.with(waiter, |s| s.set_activity(owner, ThreadActivity::RUNNABLE))
        .unwrap();
    assert_eq!(m.running(0), Some(owner));
}

#[test]
fn condition_variables_hand_the_lock_over() {
    let mut m = Machine::new();
    let process = m.process();
    let signaler = m.thread(Some(process), 30, 0);
    let low = m.thread(Some(process), 45, 1);
    let high = m.thread(Some(process), 44, 1);
    let mut user = User::new(
        &[(LOCK, 0), (KEY, 0)],
        &[(1, signaler), (2, low), (3, high)],
    );
    for (thread, tag) in [(low, 2), (high, 3)] {
        user.words.insert(LOCK, tag);
        m.with(thread, |s| {
            s.wait_condition_variable(&mut user, LOCK, KEY, tag, Timeout::Forever)
        })
        .unwrap();
        assert_eq!((user.words[&LOCK], user.words[&KEY]), (0, 1));
    }

    // The signaler has the lock, so the thread waits for that next.
    user.words.insert(LOCK, 1);
    m.with(signaler, |s| s.signal_condition_variable(&mut user, KEY, 1));
    assert_eq!(user.words[&LOCK], 1 | Handle::WAIT_MASK);
    assert_eq!(m.scheduler.lock_owner(high), Some(signaler));
    assert_eq!(user.words[&KEY], 1, "one more thread waits");
    m.with(signaler, |s| s.unlock_address(&mut user, LOCK).unwrap());
    assert_eq!(user.words[&LOCK], 3);
    assert_eq!(m.result(high), Ok(()));

    // With a free lock, the thread continues at once.
    user.words.insert(LOCK, 0);
    m.with(signaler, |s| {
        s.signal_condition_variable(&mut user, KEY, -1)
    });
    assert_eq!((user.words[&LOCK], user.words[&KEY]), (2, 0));
    assert_eq!(m.result(low), Ok(()));
}

#[test]
fn condition_variables_time_out_in_both_stages() {
    let mut m = Machine::new();
    let process = m.process();
    let signaler = m.thread(Some(process), 30, 0);
    let a = m.thread(Some(process), 44, 1);
    let b = m.thread(Some(process), 44, 1);
    let mut user = User::new(&[(LOCK, 0), (KEY, 0)], &[(1, signaler)]);
    for (thread, tick) in [(a, 100), (b, 200)] {
        m.with(thread, |s| {
            s.wait_condition_variable(&mut user, LOCK, KEY, 9, Timeout::At(tick))
        })
        .unwrap();
    }
    user.words.insert(LOCK, 1);
    m.with(signaler, |s| s.signal_condition_variable(&mut user, KEY, 1));
    assert_eq!(m.scheduler.lock_owner(a), Some(signaler));

    let core = CoreId::new(1).unwrap();
    let next = m.with(m.idle[1], |s| {
        assert_eq!(s.take_deadline(core), Some(100));
        assert_eq!(s.expire_timers(core, 99), Some(100));
        s.expire_timers(core, 100)
    });
    assert_eq!(next, Some(200));
    assert_eq!(m.result(a), Err(svc::TIMED_OUT));
    assert_eq!(m.scheduler.priority(signaler).value(), 30);
    let next = m.with(m.idle[1], |s| s.expire_timers(core, 1000));
    assert_eq!(next, None);
    assert_eq!(m.result(b), Err(svc::TIMED_OUT));
    assert!(m.scheduler.waiters.is_empty());

    let poll = m.with(a, |s| {
        s.wait_condition_variable(&mut user, LOCK, KEY, 9, Timeout::Poll)
    });
    assert_eq!(poll, Err(svc::TIMED_OUT));
}

#[test]
fn condition_variables_report_bad_locks() {
    let mut m = Machine::new();
    let process = m.process();
    let signaler = m.thread(Some(process), 30, 0);
    let a = m.thread(Some(process), 44, 1);
    let mut user = User::new(&[(LOCK, 0), (KEY, 0)], &[]);
    let wait = |m: &mut Machine, user: &mut User| {
        m.with(a, |s| {
            s.wait_condition_variable(user, LOCK, KEY, 9, Timeout::Forever)
        })
    };
    wait(&mut m, &mut user).unwrap();
    user.words.insert(LOCK, 0x55);
    m.with(signaler, |s| s.signal_condition_variable(&mut user, KEY, 1));
    assert_eq!(m.result(a), Err(svc::INVALID_STATE), "no such thread");
    wait(&mut m, &mut user).unwrap();
    user.words.remove(&LOCK);
    m.with(signaler, |s| s.signal_condition_variable(&mut user, KEY, 1));
    assert_eq!(m.result(a), Err(svc::INVALID_CURRENT_MEMORY));
    assert_eq!(wait(&mut m, &mut user), Err(svc::INVALID_CURRENT_MEMORY));
}

#[test]
fn processes_do_not_share_addresses() {
    let mut m = Machine::new();
    let processes = [m.process(), m.process()];
    let threads = processes.map(|process| m.thread(Some(process), 30, 0));
    let mut user = User::new(&[(KEY, 5)], &[]);
    for thread in threads {
        m.with(thread, |s| {
            let kind = ArbitrationType::WAIT_IF_EQUAL;
            s.wait_address(&mut user, KEY, kind, 5, Timeout::Forever)
        })
        .unwrap();
    }
    let signaler = m.thread(Some(processes[1]), 30, 1);
    m.with(signaler, |s| {
        s.signal_address(&mut user, KEY, SignalType::SIGNAL, 0, 0)
    })
    .unwrap();
    assert!(m.is_waiting(threads[0]));
    assert_eq!(m.result(threads[1]), Ok(()));
}

#[test]
fn arbiters_wake_in_order_of_priority() {
    let mut m = Machine::new();
    let process = m.process();
    let signaler = m.thread(Some(process), 20, 0);
    let mut user = User::new(&[(KEY, 5)], &[]);
    let waiters = [50, 40, 50, 30].map(|priority| m.thread(Some(process), priority, 1));
    for thread in waiters {
        m.with(thread, |s| {
            let kind = ArbitrationType::WAIT_IF_LESS_THAN;
            s.wait_address(&mut user, KEY, kind, 6, Timeout::Forever)
        })
        .unwrap();
    }
    let mut signal = |m: &mut Machine, kind, value, count| {
        m.with(signaler, |s| {
            s.signal_address(&mut user, KEY, kind, value, count)
        })
    };
    let modify = SignalType::SIGNAL_AND_MODIFY_BY_WAITING_COUNT_IF_EQUAL;
    assert_eq!(signal(&mut m, modify, 4, 1), Err(svc::INVALID_STATE));

    // One of four waiters wakes, so the value stays.
    signal(&mut m, modify, 5, 1).unwrap();
    assert_eq!(
        waiters.map(|thread| m.is_waiting(thread)),
        [true, true, true, false]
    );
    // A new priority counts while a thread waits.
    m.with(signaler, |s| {
        s.set_base_priority(waiters[2], Priority::new(35).unwrap());
    });
    signal(&mut m, SignalType::SIGNAL_AND_INCREMENT_IF_EQUAL, 5, 1).unwrap();
    assert_eq!(
        waiters.map(|thread| m.is_waiting(thread)),
        [true, true, false, false]
    );
    // The last two wake, so nobody waits anymore.
    signal(&mut m, modify, 6, 2).unwrap();
    assert!(waiters.iter().all(|&thread| !m.is_waiting(thread)));
    signal(&mut m, modify, 5, 2).unwrap();
    signal(&mut m, SignalType::SIGNAL, 0, 0).unwrap();
    assert_eq!(user.words[&KEY], 6);
}

#[test]
fn arbiters_compare_as_asked() {
    let mut m = Machine::new();
    let process = m.process();
    let a = m.thread(Some(process), 30, 0);
    let mut user = User::new(&[(KEY, -3_i32 as u32), (KEY + 4, 7)], &[]);
    let mut wait = |m: &mut Machine, address, kind, value| {
        m.with(a, |s| {
            s.wait_address(&mut user, address, kind, value, Timeout::Poll)
        })
    };
    let less = ArbitrationType::WAIT_IF_LESS_THAN;
    assert_eq!(wait(&mut m, KEY, less, -2), Err(svc::TIMED_OUT));
    assert_eq!(wait(&mut m, KEY, less, -3), Err(svc::INVALID_STATE));
    assert_eq!(wait(&mut m, 0, less, 1), Err(svc::INVALID_CURRENT_MEMORY));
    let decrement = ArbitrationType::DECREMENT_AND_WAIT_IF_LESS_THAN;
    assert_eq!(wait(&mut m, KEY, decrement, 0), Err(svc::TIMED_OUT));
    assert_eq!(wait(&mut m, KEY, decrement, -4), Err(svc::INVALID_STATE));
    let equal = ArbitrationType::WAIT_IF_EQUAL;
    assert_eq!(wait(&mut m, KEY, equal, -4), Err(svc::TIMED_OUT));
    let equal = ArbitrationType::WAIT_IF_EQUAL_64;
    assert_eq!(wait(&mut m, KEY, equal, -4), Err(svc::INVALID_STATE));
    assert_eq!(wait(&mut m, KEY, equal, 0x7_FFFF_FFFC), Err(svc::TIMED_OUT));
}

#[test]
fn objects_wake_every_waiter() {
    let mut m = Machine::new();
    let a = m.thread(None, 30, 0);
    let b = m.thread(None, 30, 1);
    let objects = [(); 3].map(|()| m.scheduler.create_object().unwrap());
    let [x, y, z] = objects;
    for (thread, list) in [(a, [x, y, z]), (b, [z, z, y])] {
        let parked = m.with(thread, |s| {
            s.wait_objects(list.iter().copied(), Timeout::Forever)
        });
        assert_eq!(parked, Ok(None));
    }
    assert!(m.scheduler.is_waiting_for(b, y) && !m.scheduler.is_waiting_for(b, x));
    m.with(m.idle[2], |s| s.set_signaled(y, true));
    assert_eq!((m.result(a), m.status(a).synced_index()), (Ok(()), Some(1)));
    assert_eq!((m.result(b), m.status(b).synced_index()), (Ok(()), Some(2)));

    let ready = m.with(a, |s| {
        s.wait_objects(objects.iter().copied(), Timeout::Forever)
    });
    assert_eq!(ready, Ok(Some(1)));
    m.with(a, |s| s.set_signaled(y, false));
    let poll = m.with(a, |s| {
        s.wait_objects(objects.iter().copied(), Timeout::Poll)
    });
    assert_eq!(poll, Err(svc::TIMED_OUT));
    for object in objects {
        m.scheduler.remove_object(object);
    }
}

#[test]
fn closed_objects_fail_only_for_threads_that_wait() {
    let mut m = Machine::new();
    let a = m.thread(None, 30, 0);
    let [x, y] = [(); 2].map(|()| m.scheduler.create_object().unwrap());
    let wait =
        |m: &mut Machine| m.with(a, |s| s.wait_objects([x, y].into_iter(), Timeout::Forever));
    assert_eq!(wait(&mut m), Ok(None));
    m.with(m.idle[1], |s| s.signal_closed(y, svc::SESSION_CLOSED));
    assert_eq!(m.result(a), Err(svc::SESSION_CLOSED));
    assert_eq!(m.status(a).synced_index(), Some(1));
    assert_eq!(wait(&mut m), Ok(Some(1)));
}

#[test]
fn waits_for_objects_can_be_cancelled() {
    let mut m = Machine::new();
    let a = m.thread(None, 30, 0);
    let x = m.scheduler.create_object().unwrap();
    let wait = |m: &mut Machine| m.with(a, |s| s.wait_objects([x].into_iter(), Timeout::At(50)));
    assert_eq!(wait(&mut m), Ok(None));
    m.with(m.idle[1], |s| s.cancel_synchronization(a));
    assert_eq!(m.result(a), Err(svc::CANCELLED));

    // Without a wait, the next one is cancelled.
    m.with(m.idle[1], |s| s.cancel_synchronization(a));
    assert_eq!(wait(&mut m), Err(svc::CANCELLED));
    assert_eq!(wait(&mut m), Ok(None));
    m.with(m.idle[1], |s| s.expire_timers(CoreId::FIRST, 50));
    assert_eq!(m.result(a), Err(svc::TIMED_OUT));
    assert_eq!(m.status(a).synced_index(), None);
}

#[test]
fn parked_threads_wake_in_order() {
    let mut m = Machine::new();
    let threads = [40, 30, 35].map(|priority| m.thread(None, priority, 0));
    let (key, other) = (1_u8, 2_u8);
    let (key, other) = (ParkKey::of(&key), ParkKey::of(&other));
    for (thread, survives) in threads.into_iter().zip([false, true, false]) {
        let parked = m.with(thread, |s| s.park(key, Timeout::Forever, survives));
        assert_eq!(parked, Ok(Waiting::Parked));
    }
    assert!(!m.scheduler.has_parked(other));
    let first = m.with(m.idle[1], |s| s.unpark_one(key, Ok(())));
    assert_eq!(first, Some(threads[0]));

    m.with(m.idle[1], |s| s.request_terminate(threads[1]));
    m.with(m.idle[1], |s| s.request_terminate(threads[2]));
    assert!(m.is_waiting(threads[1]));
    assert_eq!(m.result(threads[2]), Err(svc::TERMINATION_REQUESTED));
    let error = m.with(threads[2], |s| s.park(key, Timeout::Forever, false));
    assert_eq!(error, Err(svc::TERMINATION_REQUESTED));
    m.with(m.idle[1], |s| s.unpark_all(key, Ok(())));
    assert_eq!(m.result(threads[1]), Ok(()));
}

#[test]
fn only_some_parked_threads_can_be_cancelled() {
    let mut m = Machine::new();
    let [a, b] = [0, 1].map(|core| m.thread(None, 30, core));
    let key = ParkKey::of(&1_u8);
    let forever = Timeout::Forever;
    assert_eq!(m.scheduler.first_parked(key), None);
    let _ = m.with(a, |s| s.park(key, forever, false)).unwrap();
    let _ = m.with(b, |s| s.park_cancellable(key, forever)).unwrap();
    assert_eq!(m.scheduler.first_parked(key), Some(a));
    for thread in [a, b] {
        m.with(m.idle[2], |s| s.cancel_synchronization(thread));
    }
    assert!(m.is_waiting(a));
    assert_eq!(m.result(b), Err(svc::CANCELLED));

    // The first one is cancelled with its next wait that allows it.
    m.with(m.idle[2], |s| s.unpark_all(key, Ok(())));
    let parked = m.with(a, |s| s.park_cancellable(key, forever));
    assert_eq!(parked, Err(svc::CANCELLED));
    let parked = m.with(a, |s| s.park_cancellable(key, forever));
    assert_eq!(parked, Ok(Waiting::Parked));
    m.with(m.idle[2], |s| s.request_terminate(a));
    let parked = m.with(a, |s| s.park_cancellable(key, forever));
    assert_eq!(parked, Err(svc::TERMINATION_REQUESTED));
}

#[test]
fn timers_for_one_tick_keep_their_order() {
    let mut m = Machine::new();
    let threads = [(); 3].map(|()| m.thread(None, 30, 0));
    for (thread, tick) in threads.into_iter().zip([70, 60, 70]) {
        let _ = m.with(thread, |s| s.sleep(Timeout::At(tick)));
    }
    let next = m.with(m.idle[0], |s| s.expire_timers(CoreId::FIRST, 60));
    assert_eq!(next, Some(70));
    assert_eq!(m.running(0), Some(threads[1]));
    let _ = m.with(threads[1], |s| s.sleep(Timeout::Forever));
    m.with(m.idle[0], |s| s.expire_timers(CoreId::FIRST, 70));
    assert_eq!(m.running(0), Some(threads[0]));
}

#[test]
fn processes_synchronize_with_one_timer() {
    let mut m = Machine::new();
    let process = m.process();
    let [a, b, c] = [(); 3].map(|()| m.thread(Some(process), 30, 0));
    let wait = |m: &mut Machine, thread, timeout| {
        m.with(thread, |s| s.synchronize_process(process, timeout))
    };
    assert_eq!(wait(&mut m, a, Timeout::Forever), Ok(Waiting::Parked));
    assert_eq!(wait(&mut m, b, Timeout::At(90)), Ok(Waiting::Parked));
    assert_eq!(wait(&mut m, c, Timeout::At(95)), Err(svc::BUSY));
    m.with(m.idle[0], |s| s.expire_timers(CoreId::FIRST, 90));
    assert_eq!([a, b].map(|t| m.result(t)), [Err(svc::TIMED_OUT); 2]);

    assert_eq!(wait(&mut m, a, Timeout::Forever), Ok(Waiting::Parked));
    assert_eq!(wait(&mut m, b, Timeout::Poll), Ok(Waiting::Done));
    assert_eq!(m.result(a), Err(svc::TIMED_OUT));
}

#[test]
fn pinned_threads_keep_the_core() {
    let mut m = Machine::new();
    let process = m.process();
    let a = m.thread(Some(process), 40, 0);
    let b = m.thread(Some(process), 30, 1);
    let other = m.thread(None, 25, 0);
    let _ = m.with(other, |s| s.sleep(Timeout::Forever));
    assert!(m.with(a, |s| s.pin_current_thread()));
    assert_eq!(m.scheduler.priority(a).value(), 19, "above its process");
    assert!(m.status(a).is_pinned());
    m.with(b, |s| s.set_core_mask(b, 0, 0b0001).unwrap());
    assert_eq!(m.running(0), Some(a));

    // Pausing has to wait until the thread is not pinned anymore.
    let outside = m.thread(None, 50, 2);
    m.with(outside, |s| s.set_activity(a, ThreadActivity::PAUSED))
        .unwrap();
    assert_eq!(m.running(0), Some(a));
    let paused = m.with(outside, |s| s.wait_paused(a));
    assert_eq!(paused, Ok(Progress::Done));
    assert!(m.is_waiting(outside));
    m.with(a, |s| s.unpin_current_thread());
    assert!(!m.is_waiting(outside));
    assert_eq!(m.running(0), Some(b));
    assert_eq!(m.scheduler.base_priority(a).value(), 40);
}

#[test]
fn exceptions_are_handled_one_after_another() {
    let mut m = Machine::new();
    let process = m.process();
    let a = m.thread(Some(process), 40, 0);
    let b = m.thread(Some(process), 30, 1);
    let enter = |m: &mut Machine, thread| m.with(thread, |s| s.enter_user_exception(process));
    assert_eq!(enter(&mut m, a), Ok(Waiting::Done));
    assert_eq!(enter(&mut m, b), Ok(Waiting::Parked));
    assert_eq!(m.scheduler.priority(a).value(), 30);
    assert!(!m.with(b, |s| s.release_user_exception(process, b)));
    assert!(m.with(a, |s| s.release_user_exception(process, a)));
    assert_eq!(m.scheduler.exception_thread(process), Some(b));
    m.with(b, |s| s.exit_current_thread());
    assert_eq!(m.scheduler.exception_thread(process), None);
}

#[test]
fn threads_end_in_steps() {
    let mut m = Machine::new();
    let process = m.process();
    let a = m.thread(Some(process), 40, 0);
    let waiter = m.thread(None, 30, 1);
    let object = m.scheduler.thread_object(a);
    let _ = m.with(waiter, |s| {
        s.wait_objects([object].into_iter(), Timeout::Forever)
    });

    assert_eq!(
        m.with(m.idle[2], |s| s.request_terminate(a)),
        RunState::Runnable
    );
    assert_eq!(m.scheduler.priority(a), Priority::TERMINATING);
    assert_eq!(
        m.scheduler.take_terminate_cores(),
        CoreMask::only(CoreId::FIRST)
    );
    assert_eq!(m.status(a).dpc(), Dpc::TERMINATING);
    let error = m.with(a, |s| {
        s.wait_objects([object].into_iter(), Timeout::Forever)
    });
    assert_eq!(error, Err(svc::TERMINATION_REQUESTED));

    m.with(a, |s| s.exit_current_thread());
    assert_eq!(m.running(0), None);
    assert!(m.is_waiting(waiter));
    m.with(m.idle[3], |s| s.finish_exit(a));
    assert_eq!(m.result(waiter), Ok(()));
    m.scheduler.remove_thread(a);
    assert_eq!(m.scheduler.threads.get(a).map(|_| ()), None);
}

#[test]
fn threads_that_never_ran_end_at_once() {
    let mut m = Machine::new();
    let thread = m
        .scheduler
        .add_thread(20, parameters(None, Priority::LOWEST, 0))
        .unwrap();
    let state = m.with(m.idle[0], |s| s.request_terminate(thread));
    assert_eq!(state, RunState::Terminated);
    let error = m.with(m.idle[0], |s| s.start_thread(thread));
    assert_eq!(error, Err(svc::TERMINATION_REQUESTED));
}

#[test]
fn removed_owners_release_their_waiters() {
    let mut m = Machine::new();
    let process = m.process();
    let owner = m.thread(Some(process), 40, 0);
    let waiters = [30, 31].map(|priority| m.thread(Some(process), priority, 1));
    let mut user = User::new(&[(LOCK, 1 | Handle::WAIT_MASK)], &[(1, owner)]);
    for thread in waiters {
        let _ = m.with(thread, |s| s.lock_address(&mut user, Handle(1), LOCK, 1));
    }
    m.with(owner, |s| s.exit_current_thread());
    m.with(m.idle[0], |s| s.remove_thread(owner));
    assert_eq!(waiters.map(|t| m.result(t)), [Err(svc::INVALID_STATE); 2]);
    assert_eq!(m.scheduler.locks.len(), 0);
}

#[test]
fn idle_counts_are_optional() {
    let mut m = Machine::new();
    let process = m.process();
    m.scheduler.enable_idle_count();
    let a = m.thread(Some(process), 40, 0);
    let running = m.scheduler.running_threads(process)[0];
    assert_eq!((running.thread, running.switch_count), (Some(a), 1));
    let _ = m.with(a, |s| s.sleep(Timeout::Forever));
    assert_eq!(m.cores[0].idle_count(), 2);
}

/// Random operations, with the checks after every step.
#[test]
fn random_steps_keep_the_state_consistent() {
    let mut random = TinyMt::from_seed(99);
    let mut m = Machine::new();
    let process = m.process();
    let threads: [_; 24] =
        core::array::from_fn(|i| m.thread(Some(process), 25 + i as i32 % 30, i % 4));
    let handles: Vec<_> = (1..).zip(threads).collect();
    let mut user = User::new(&[], &handles);
    let locks: Vec<u64> = (0..6).map(|i| LOCK + 4 * i).collect();
    let objects = [(); 4].map(|()| m.scheduler.create_object().unwrap());
    let light = [const { LightLock::new() }; 3];
    for &address in locks.iter().chain([KEY, KEY + 4].iter()) {
        user.words.insert(address, 0);
    }

    for _ in 0..30_000 {
        let core = random.next_u32() as usize % NUM_CORES;
        let Some(current) = m.running(core) else {
            m.now += 5;
            let (core, now) = (CoreId::new(core).unwrap(), m.now);
            m.with(m.idle[core.index()], |s| {
                s.expire_timers(core, now);
                s.set_signaled(objects[0], true);
                s.set_signaled(objects[0], false);
            });
            for key in [KEY, KEY + 4] {
                // Only a thread of the process can signal, so borrow one.
                m.with(threads[0], |s| {
                    s.signal_condition_variable(&mut user, key, 1);
                    let _ = s.signal_address(&mut user, key, SignalType::SIGNAL, 0, 1);
                });
            }
            continue;
        };
        let own = handles.iter().find(|(_, thread)| *thread == current);
        let own = own.unwrap().0;
        let pick = random.next_u32() as usize;
        let timeout = match random.next_u32() % 3 {
            0 => Timeout::Forever,
            _ => Timeout::At(m.now + 20),
        };
        let lock = locks[pick % locks.len()];
        let holds = |user: &User, lock: u64| user.words[&lock] & !Handle::WAIT_MASK == own;
        let held_light = light.iter().find(|lock| lock.is_locked_by(current));
        match random.next_u32() % 12 {
            0..=2 => {
                if let Some(&lock) = locks.iter().find(|&&lock| holds(&user, lock)) {
                    m.with(current, |s| s.unlock_address(&mut user, lock).unwrap());
                } else if user.words[&lock] == 0 {
                    user.words.insert(lock, own);
                } else {
                    let owner = user.words[&lock] & !Handle::WAIT_MASK;
                    user.words.insert(lock, owner | Handle::WAIT_MASK);
                    let _ = m.with(current, |s| {
                        s.lock_address(&mut user, Handle(owner), lock, own)
                    });
                }
            }
            3 => {
                if let Some(&lock) = locks.iter().find(|&&lock| holds(&user, lock)) {
                    let key = KEY + 4 * (pick as u64 % 2);
                    let _ = m.with(current, |s| {
                        s.wait_condition_variable(&mut user, lock, key, own, timeout)
                    });
                }
            }
            4 | 5 => match held_light {
                Some(lock) if lock.try_unlock(current) => {}
                Some(lock) => m.with(current, |s| s.release_light_lock(lock)),
                None => {
                    let lock = &light[pick % light.len()];
                    if let Err(seen) = lock.try_lock(current) {
                        let _ = m.with(current, |s| s.wait_light_lock(lock, seen));
                    }
                }
            },
            6 if held_light.is_none() => {
                let _ = m.with(current, |s| {
                    s.wait_objects(objects.iter().copied(), timeout)
                });
            }
            7 => {
                let priority = Priority::new(24 + (pick % 40) as i32).unwrap();
                m.with(current, |s| {
                    s.set_base_priority(threads[pick % 24], priority)
                });
            }
            8 => {
                let mask = random.next_u64() & 0xF;
                let target = threads[pick % 24];
                if mask != 0 {
                    let _ = m.with(current, |s| s.set_core_mask(target, -1, mask));
                }
            }
            9 => {
                let kinds = [
                    YieldType::WITHOUT_CORE_MIGRATION,
                    YieldType::WITH_CORE_MIGRATION,
                    YieldType::TO_ANY_THREAD,
                ];
                m.with(current, |s| s.yield_current_thread(kinds[pick % 3]));
            }
            10 => {
                let target = threads[pick % 24];
                if target != current {
                    let kinds = [ThreadActivity::PAUSED, ThreadActivity::RUNNABLE];
                    let _ = m.with(current, |s| s.set_activity(target, kinds[pick / 24 % 2]));
                }
            }
            _ => {
                m.now += 3;
                let (core, now) = (CoreId::new(core).unwrap(), m.now);
                m.with(current, |s| s.expire_timers(core, now));
            }
        }
    }
}
