// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::boxed::Box;
use std::string::String;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::{Arc, Mutex};
use std::vec::Vec;

use ams_kern_arch::gic::{InterruptId, Trigger};
use ams_kern_arch::timer;
use ams_kern_arch::user::Fault;
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::cpu::CoreId;
use ams_kern_core::resource::Resource;
use ams_kern_core::scheduler::{ParkKey, Timeout};
use ams_results::svc;
use ams_svc::TICKS_PER_SECOND;

use crate::cell::SchedulerCell;
use crate::interrupt::Handler;
use crate::mutex::{InterruptMutex, LightCondvar, LightMutex, SpinMutex};
use crate::resource_limit::{Reservation, ResourceLimit};
use crate::simulation::Simulation;
use crate::slab::{self, Kind, Object, Slab};
use crate::{cache, interrupt, sched, thread};

/// What happened, in order.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn add(&self, entry: impl Into<String>) {
        self.0.lock().unwrap().push(entry.into());
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

fn leaked<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

#[test]
fn more_important_threads_run_at_once() {
    let simulation = Simulation::new();
    let log = Log::default();
    let spawn = |priority: i32| {
        let log = log.clone();
        simulation.spawn(priority, move || log.add(std::format!("{priority}")))
    };
    let threads = [spawn(30), spawn(10), spawn(20)];
    assert!(log.take().is_empty());
    simulation.run();
    assert_eq!(log.take(), ["10", "20", "30"]);
    assert!(threads.iter().all(|thread| thread.has_ended()));
}

#[test]
fn switches_wait_for_the_last_guard() {
    let simulation = Simulation::new();
    let log = Log::default();
    let key = leaked(0_u8);
    let sleeper = simulation.spawn(10, {
        let log = log.clone();
        move || {
            log.add("sleep");
            let _ = sched::lock().park(ParkKey::of(key), Timeout::Forever, false);
            log.add("awake");
        }
    });
    let waker = simulation.spawn(20, {
        let log = log.clone();
        move || {
            let mutex = SpinMutex::new(1);
            let guard = mutex.lock();
            let dispatch = sched::disable_dispatch();
            sched::lock().unpark_one(ParkKey::of(key), Ok(()));
            log.add("woken");
            drop(guard);
            log.add("unlocked");
            drop(dispatch);
            log.add("free");
        }
    });
    simulation.run();
    let expected = ["sleep", "woken", "unlocked", "awake", "free"];
    assert_eq!(log.take(), expected);
    assert!(sleeper.has_ended() && waker.has_ended());
}

#[test]
fn light_mutexes_go_to_the_most_important_waiter() {
    let simulation = Simulation::new();
    let log = Log::default();
    let mutex = leaked(LightMutex::new(0));
    let start = leaked(0_u8);

    let owner = simulation.spawn(40, move || {
        let mut value = mutex.lock();
        *value += 1;
        let _ = sched::lock().park(ParkKey::of(start), Timeout::Forever, false);
        *value += 1;
    });
    simulation.run();
    let waiters = [(30, "first"), (20, "second"), (30, "third")].map(|(priority, name)| {
        let log = log.clone();
        let thread = simulation.spawn(priority, move || {
            let mut value = mutex.lock();
            assert!(mutex.is_locked_by_current_thread());
            *value += 1;
            log.add(name);
        });
        simulation.run();
        thread
    });
    assert_eq!(owner.priority(), 20);
    assert!(log.take().is_empty());

    sched::lock().unpark_all(ParkKey::of(start), Ok(()));
    simulation.run();
    assert_eq!(log.take(), ["second", "first", "third"]);
    assert!(owner.has_ended() && waiters.iter().all(|thread| thread.has_ended()));
    let last = simulation.spawn(5, || assert_eq!(*mutex.lock(), 5));
    simulation.run();
    assert!(last.has_ended());
}

#[test]
fn condition_variables_wake_everyone_or_end_in_time() {
    let simulation = Simulation::new();
    let log = Log::default();
    let state = leaked((LightMutex::new(false), LightCondvar::new()));
    let start = timer::tick();
    let threads = [("short", 100), ("long", 1000)].map(|(name, ticks)| {
        let log = log.clone();
        simulation.spawn(20, move || {
            let guard = state.0.lock();
            let guard = state.1.wait(guard, Timeout::At(start + ticks), false);
            log.add(std::format!("{name} {} {}", *guard, timer::tick() - start));
        })
    });
    simulation.run();
    simulation.advance(500);
    assert_eq!(log.take(), ["short false 100"]);
    let setter = simulation.spawn(30, || {
        *state.0.lock() = true;
        state.1.notify_all();
    });
    simulation.run();
    assert_eq!(log.take(), ["long true 500"]);
    assert!(setter.has_ended() && threads.iter().all(|thread| thread.has_ended()));
}

#[test]
fn terminated_threads_do_not_wait() {
    let simulation = Simulation::new();
    let state = leaked((LightMutex::new(()), LightCondvar::new()));
    let ended = leaked(AtomicUsize::new(0));
    let wait = move |survives: bool| {
        move || {
            let guard = state.0.lock();
            let guard = state.1.wait(guard, Timeout::Forever, survives);
            drop(guard);
            // Now it returns at once.
            drop(state.1.wait(state.0.lock(), Timeout::Forever, false));
            ended.fetch_add(1, SeqCst);
        }
    };
    let threads = [false, true].map(|survives| simulation.spawn(20, wait(survives)));
    simulation.run();
    for thread in &threads {
        sched::lock().request_terminate(thread.key());
    }
    simulation.run();
    assert_eq!(ended.load(SeqCst), 1);
    state.1.notify_all();
    simulation.run();
    assert_eq!(ended.load(SeqCst), 2);
    assert!(threads.iter().all(|thread| thread.has_ended()));
}

#[test]
fn time_belongs_to_the_thread_that_ran() {
    let simulation = Simulation::new();
    let busy = simulation.spawn(20, || {
        // The idle thread gets its time when it leaves the core, so this is not known earlier.
        let idle_time = sched::idle_time(None).unwrap();
        // The clock only moves here because the test does it.
        timer::advance_to(timer::tick() + 700);
        let _ = sched::lock().sleep(Timeout::At(timer::tick() + 50));
        assert_eq!(sched::idle_time(Some(CoreId::FIRST)), Some(idle_time + 50));
        timer::advance_to(timer::tick() + 30);
        let time_on = |core| sched::cpu_time(thread::current(), core);
        assert_eq!(time_on(None), 730);
        assert_eq!(time_on(Some(CoreId::FIRST)), 30);
        assert_eq!(time_on(CoreId::new(1)), 0);
        assert_eq!(sched::idle_time(CoreId::new(1)), None);
    });
    simulation.run();
    assert_eq!(busy.control().cpu_time(), 700);
    simulation.advance(60);
    assert_eq!(busy.control().cpu_time(), 730);
    assert!(busy.has_ended());
}

#[test]
fn the_scheduler_lock_protects_other_values() {
    let _simulation = Simulation::new();
    static VALUE: SchedulerCell<u32> = SchedulerCell::new(3);
    let mut guard = sched::lock();
    assert!(sched::is_locked_by_current_thread());
    let (scheduler, token) = guard.split();
    *VALUE.borrow_mut(token) += 1;
    assert_eq!(scheduler.current_thread(), thread::current().key());
    assert_eq!(*VALUE.borrow(token), 4);
    drop(guard);
    assert!(!sched::is_locked_by_current_thread());

    static OTHER: InterruptMutex<u32> = InterruptMutex::new(1);
    let guard = OTHER.lock();
    assert!(!ams_kern_arch::cpu::are_interrupts_enabled());
    drop(guard);
    assert!(ams_kern_arch::cpu::are_interrupts_enabled());
}

/// An object that notes its end.
struct Probe {
    name: &'static str,
    log: Option<Log>,
    other: Option<slab::KRef<Probe>>,
}

struct Farewell(Option<Log>, &'static str);

impl Drop for Farewell {
    fn drop(&mut self) {
        if let Some(log) = &self.0 {
            let free = Probe::slab().free();
            log.add(std::format!("{} left, {free} free", self.1));
        }
    }
}

impl Object for Probe {
    const KIND: Kind = Kind::Debug;
    const EMPTY: Self = Self {
        name: "",
        log: None,
        other: None,
    };
    type Leftover = Farewell;

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<Probe> = Slab::new();
        static MEMORY: std::sync::Once = std::sync::Once::new();
        MEMORY.call_once(|| {
            SLAB.initialize(Box::leak(Box::new_uninit_slice(3)));
        });
        &SLAB
    }

    fn destroy(&mut self) -> Farewell {
        if let Some(log) = &self.log {
            log.add(std::format!("{} ends", self.name));
        }
        self.other = None;
        Farewell(self.log.take(), self.name)
    }
}

fn probe(name: &'static str, log: &Log) -> slab::UniqueRef<Probe> {
    let mut probe = Probe::slab().allocate().expect("a slot is free");
    probe.name = name;
    probe.log = Some(log.clone());
    probe
}

#[test]
fn objects_end_later_and_in_order() {
    let _simulation = Simulation::new();
    let log = Log::default();
    let first = probe("first", &log).share();
    let mut second = probe("second", &log);
    second.other = Some(first.clone());
    let second = second.share();
    let third = probe("third", &log);
    assert!(Probe::slab().allocate().is_none());
    assert_eq!(Probe::slab().peak(), 3);
    assert_eq!((first.index(), second.index(), third.index()), (0, 1, 2));

    // References can go away under any lock.
    {
        let _guard = sched::lock();
        drop(first);
        drop(second);
        drop(third);
    }
    assert!(log.take().is_empty());
    assert_eq!(Probe::slab().free(), 0);
    slab::destroy_closed();
    assert_eq!(
        log.take(),
        [
            "third ends",
            "third left, 1 free",
            "second ends",
            "second left, 2 free",
            "first ends",
            "first left, 3 free",
        ]
    );
}

#[test]
fn weak_references_only_find_their_own_object() {
    let _simulation = Simulation::new();
    let log = Log::default();
    let object = probe("old", &log).share();
    let weak = object.downgrade();
    let found = weak.upgrade().expect("the object exists");
    assert!(found.is(&object));
    drop(object);
    assert_eq!(found.name, "old");
    drop(found);
    assert!(weak.upgrade().is_none());
    slab::destroy_closed();

    let unshared = probe("new", &log);
    assert_eq!(unshared.index(), weak_index(&weak));
    assert_eq!(Probe::slab().iter().count(), 0);
    let object = unshared.share();
    assert!(weak.upgrade().is_none());
    assert_eq!(Probe::slab().iter().count(), 1);
    drop(object);
    slab::destroy_closed();
    assert_eq!(Probe::slab().free(), 3);
}

#[test]
fn references_can_be_without_a_type() {
    let _simulation = Simulation::new();
    let log = Log::default();
    let object = probe("object", &log).share();
    let any = slab::AnyRef::from(object.clone());
    assert_eq!((size_of_val(&any), object.count()), (4, 2));
    assert!(any.get::<ResourceLimit>().is_none());
    drop(object);
    slab::destroy_closed();
    assert_eq!(any.get::<Probe>().map(|probe| probe.name), Some("object"));
    assert!(log.take().is_empty());
    drop(any);
    slab::destroy_closed();
    assert_eq!(log.take(), ["object ends", "object left, 3 free"]);
}

fn weak_index(weak: &slab::WeakRef<Probe>) -> usize {
    (0..Probe::slab().capacity())
        .find(|index| std::format!("{weak:?}").starts_with(&std::format!("WeakRef(#{index}.")))
        .unwrap()
}

fn limit() -> slab::KRef<ResourceLimit> {
    static MEMORY: std::sync::Once = std::sync::Once::new();
    MEMORY.call_once(|| {
        ResourceLimit::slab().initialize(Box::leak(Box::new_uninit_slice(4)));
    });
    ResourceLimit::slab()
        .allocate()
        .expect("a slot is free")
        .share()
}

#[test]
fn reservations_wait_for_announced_resources() {
    let simulation = Simulation::new();
    let log = Log::default();
    let limit = limit();
    limit.set_limit(Resource::Threads, 4).unwrap();
    let held = Reservation::new(&limit, Resource::Threads, 3).unwrap();
    assert!(Reservation::new(&limit, Resource::Threads, 2).is_none());
    held.announce_release();

    let start = timer::tick();
    let spawn = |name: &'static str, value| {
        let (limit, log) = (limit.clone(), log.clone());
        simulation.spawn(20, move || {
            let reservation = Reservation::new(&limit, Resource::Threads, value);
            let result = reservation.is_some();
            log.add(std::format!("{name} {result} {}", timer::tick() - start));
        })
    };
    let waits = spawn("waits", 3);
    let full = spawn("full", 5);
    simulation.run();
    assert_eq!(log.take(), ["full false 0"]);
    simulation.advance(1000);
    // The drop can block, so the idle thread must not do it.
    let dropper = simulation.spawn(20, move || drop(held));
    simulation.run();
    assert_eq!(log.take(), ["waits true 1000"]);
    assert!([&waits, &full, &dropper].iter().all(|t| t.has_ended()));
    assert_eq!(limit.accounts().current(Resource::Threads), 0);

    let never = Reservation::new(&limit, Resource::Threads, 4).unwrap();
    never.announce_release();
    let late = spawn("late", 1);
    simulation.run();
    simulation.advance(20 * TICKS_PER_SECOND);
    let expected = std::format!("late false {}", 1000 + 10 * TICKS_PER_SECOND);
    assert_eq!(log.take(), [expected]);
    drop(never);
    assert!(late.has_ended());
    assert_eq!(limit.accounts().current(Resource::Threads), 0);
    drop(limit);
    slab::destroy_closed();
}

#[test]
fn interrupts_of_devices_signal_objects() {
    let simulation = Simulation::new();
    let log = Log::default();
    let id = InterruptId::new(100).unwrap();
    let object = sched::lock().create_object().unwrap();
    let handler = Handler::Signal(object);
    assert_eq!(interrupt::bind(id, Trigger::Level, handler), Ok(()));
    assert_eq!(interrupt::bind(id, Trigger::Edge, handler), Err(svc::BUSY));
    let timer = InterruptId::PHYSICAL_TIMER;
    assert_eq!(
        interrupt::bind(timer, Trigger::Level, handler),
        Err(svc::OUT_OF_RANGE)
    );

    let waiter = simulation.spawn(20, {
        let log = log.clone();
        move || {
            let _ = sched::lock().wait_objects([object].into_iter(), Timeout::Forever);
            log.add("signaled");
        }
    });
    simulation.run();
    simulation.interrupt(InterruptId::new(101).unwrap());
    simulation.run();
    assert!(log.take().is_empty());
    simulation.interrupt(id);
    assert!(!sched::lock().is_signaled(object));
    simulation.run();
    assert_eq!(log.take(), ["signaled"]);
    assert!(waiter.has_ended());

    sched::lock().set_signaled(object, false);
    interrupt::clear(id);
    simulation.interrupt(id);
    interrupt::unbind(id);
    sched::lock().remove_object(object);
    simulation.run();
}

#[test]
fn handlers_run_on_the_idle_thread() {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let simulation = Simulation::new();
    let id = InterruptId::MEMORY_CONTROLLER;
    let call = || {
        assert!(std::ptr::eq(
            thread::current(),
            thread::idle_thread(CoreId::FIRST)
        ));
        CALLS.fetch_add(1, SeqCst);
        interrupt::clear(InterruptId::MEMORY_CONTROLLER);
    };
    interrupt::bind(id, Trigger::Level, Handler::Call(call)).unwrap();
    for calls in 1..3 {
        simulation.interrupt(id);
        simulation.run();
        assert_eq!(CALLS.load(SeqCst), calls);
    }
    interrupt::unbind(id);
}

#[test]
fn maintenance_works_on_whole_lines_of_the_process() {
    let _simulation = Simulation::new();
    let address = ProcessAddress::new;
    assert_eq!(cache::flush_process(address(0x1010), 0x35), Ok(()));
    assert_eq!(cache::invalidate_process(address(0x1010), 0x10), Ok(()));
    assert_eq!(cache::invalidate_process(address(0x1010), 0x100), Ok(()));
    assert_eq!(cache::invalidate_process(address(0x1000), 0), Ok(()));
    assert_eq!(cache::store_process(address(u64::MAX), 2), Err(Fault));
    let last = address((1 << 48) - 1);
    assert_eq!(cache::store_process(last, 2), Err(Fault));
    cache::flush_all();
    cache::invalidate_instructions();
}
