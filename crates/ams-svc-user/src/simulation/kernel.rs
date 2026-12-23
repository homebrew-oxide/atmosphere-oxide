// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::any::Any;
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::boxed::Box;
use std::collections::BTreeMap;
use std::string::String;
use std::sync::{Arc, MutexGuard};
use std::vec::Vec;
use std::{format, panic};

use ams_results::{Result, svc};
use ams_svc::{Handle, SignalType};
use ams_util::TinyMt;

use super::memory::Memory;
use super::{MAIN_THREAD_PRIORITY, Process, enter};

const WAIT_MASK: u32 = Handle::WAIT_MASK;

/// The start of a thread. It may unwind, which is how `exit_thread` ends the
/// host thread.
pub type Entry = extern "C-unwind" fn(usize) -> !;

#[derive(Clone, Copy, Debug)]
pub enum Object {
    /// By the handle that the thread got when it was created.
    Thread(u32),
    WritableEvent(usize),
    ReadableEvent(usize),
}

/// What a blocked thread waits for. Addresses are the keys that the kernel uses.
#[derive(Clone, Debug)]
pub enum Wait {
    Sleep,
    Lock { tag: usize },
    Key { key: usize, tag: usize },
    Address(usize),
    Objects(Vec<Object>),
}

#[derive(Debug)]
enum State {
    Created { entry: Entry, argument: usize },
    Ready,
    Waiting { wait: Wait, deadline: Option<i64> },
    Ended,
}

struct Thread {
    id: u64,
    priority: i32,
    /// When it became ready or began to wait. Smaller means longer ago.
    order: u64,
    state: State,
    is_paused: bool,
    is_cancelled: bool,
    /// The result of the last wait.
    outcome: Result<usize>,
}

struct Event {
    is_signaled: bool,
    interrupt: Option<i32>,
}

pub struct Kernel {
    /// Nanoseconds since the start.
    pub now: i64,
    pub is_over: bool,
    pub failure: Option<Box<dyn Any + Send>>,
    pub memory: Memory,
    running: u32,
    main: u32,
    threads: BTreeMap<u32, Thread>,
    events: Vec<Event>,
    handles: BTreeMap<u32, Object>,
    next_handle: u32,
    next_order: u64,
    random: Option<TinyMt>,
}

impl Kernel {
    pub fn new(random: Option<TinyMt>) -> (Self, u32) {
        let mut kernel = Self {
            now: 0,
            is_over: false,
            failure: None,
            memory: Memory::default(),
            running: 0,
            main: 0,
            threads: BTreeMap::new(),
            events: Vec::new(),
            handles: BTreeMap::new(),
            next_handle: 0x8000,
            next_order: 0,
            random,
        };
        let main = kernel.add_thread(MAIN_THREAD_PRIORITY, State::Ready);
        kernel.running = main;
        kernel.main = main;
        (kernel, main)
    }

    fn next_order(&mut self) -> u64 {
        self.next_order += 1;
        self.next_order
    }

    fn add_handle(&mut self, object: impl FnOnce(u32) -> Object) -> u32 {
        // Handles of the console change in their upper half as well.
        loop {
            self.next_handle = (self.next_handle + 0x1_0001) & 0x1FFF_FFFF;
            if !self.handles.contains_key(&self.next_handle) {
                break;
            }
        }
        let handle = self.next_handle;
        self.handles.insert(handle, object(handle));
        handle
    }

    fn add_thread(&mut self, priority: i32, state: State) -> u32 {
        let handle = self.add_handle(Object::Thread);
        let order = self.next_order();
        let thread = Thread {
            id: 0x80 + self.threads.len() as u64,
            priority,
            order,
            state,
            is_paused: false,
            is_cancelled: false,
            outcome: Ok(0),
        };
        self.threads.insert(handle, thread);
        handle
    }

    fn object(&self, handle: Handle) -> Result<Object> {
        match handle {
            Handle::CURRENT_THREAD => Ok(Object::Thread(self.running)),
            Handle(raw) => self.handles.get(&raw).copied().ok_or(svc::INVALID_HANDLE),
        }
    }

    fn thread(&mut self, handle: Handle) -> Result<&mut Thread> {
        match self.object(handle)? {
            Object::Thread(thread) => Ok(self.threads.get_mut(&thread).unwrap()),
            _ => Err(svc::INVALID_HANDLE),
        }
    }

    pub fn open_handles(&self) -> usize {
        self.handles.len()
    }

    pub fn is_waiting(&mut self, handle: Handle) -> bool {
        let thread = self.thread(handle).expect("not a thread");
        matches!(thread.state, State::Waiting { .. })
    }

    pub fn close(&mut self, handle: Handle) -> Result {
        let closed = self.handles.remove(&handle.0);
        closed.map(|_| ()).ok_or(svc::INVALID_HANDLE)
    }

    pub fn create_thread(&mut self, entry: Entry, argument: usize, priority: i32) -> Result<u32> {
        if !(0..=63).contains(&priority) {
            return Err(svc::INVALID_PRIORITY);
        }
        Ok(self.add_thread(priority, State::Created { entry, argument }))
    }

    pub fn start_thread(&mut self, handle: Handle, process: &Arc<Process>) -> Result {
        let Object::Thread(raw) = self.object(handle)? else {
            return Err(svc::INVALID_HANDLE);
        };
        let order = self.next_order();
        let thread = self.threads.get_mut(&raw).unwrap();
        let State::Created { entry, argument } = thread.state else {
            return Err(svc::INVALID_STATE);
        };
        thread.state = State::Ready;
        thread.order = order;
        let process = process.clone();
        std::thread::spawn(move || {
            enter(Some(process.clone()), raw);
            process.wait_until_running(process.lock());
            // The entry point ends by unwinding, with this payload or with a real panic.
            let Err(payload) = panic::catch_unwind(|| entry(argument));
            if !payload.is::<ThreadEnd>() {
                let mut kernel = process.lock();
                kernel.failure = Some(payload);
                kernel.is_over = true;
                process.switched.notify_all();
            }
        });
        Ok(())
    }

    pub fn end_current_thread(&mut self) {
        let running = self.running;
        self.threads.get_mut(&running).unwrap().state = State::Ended;
        self.wake_waiters_of(
            |object| matches!(object, Object::Thread(thread) if *thread == running),
        );
    }

    pub fn thread_id(&mut self, handle: Handle) -> Result<u64> {
        Ok(self.thread(handle)?.id)
    }

    pub fn priority(&mut self, handle: Handle) -> Result<i32> {
        Ok(self.thread(handle)?.priority)
    }

    pub fn set_priority(&mut self, handle: Handle, priority: i32) -> Result {
        if !(0..=63).contains(&priority) {
            return Err(svc::INVALID_PRIORITY);
        }
        self.thread(handle)?.priority = priority;
        Ok(())
    }

    pub fn set_paused(&mut self, handle: Handle, is_paused: bool) -> Result {
        let thread = self.thread(handle)?;
        if thread.is_paused == is_paused {
            return Err(svc::INVALID_STATE);
        }
        thread.is_paused = is_paused;
        Ok(())
    }

    pub fn create_event(&mut self, interrupt: Option<i32>) -> usize {
        self.events.push(Event {
            is_signaled: false,
            interrupt,
        });
        self.events.len() - 1
    }

    pub fn add_event_handle(&mut self, event: usize, is_writable: bool) -> u32 {
        self.add_handle(|_| match is_writable {
            true => Object::WritableEvent(event),
            false => Object::ReadableEvent(event),
        })
    }

    fn signal(&mut self, event: usize) {
        self.events[event].is_signaled = true;
        self.wake_waiters_of(|object| matches!(object, Object::ReadableEvent(e) if *e == event));
    }

    pub fn signal_event(&mut self, handle: Handle) -> Result {
        let Object::WritableEvent(event) = self.object(handle)? else {
            return Err(svc::INVALID_HANDLE);
        };
        self.signal(event);
        Ok(())
    }

    pub fn raise_interrupt(&mut self, interrupt: i32) {
        for event in 0..self.events.len() {
            if self.events[event].interrupt == Some(interrupt) {
                self.signal(event);
            }
        }
    }

    pub fn clear_event(&mut self, handle: Handle) -> Result {
        match self.object(handle)? {
            Object::WritableEvent(event) | Object::ReadableEvent(event) => {
                self.events[event].is_signaled = false;
                Ok(())
            }
            Object::Thread(_) => Err(svc::INVALID_HANDLE),
        }
    }

    pub fn reset_signal(&mut self, handle: Handle) -> Result {
        let Object::ReadableEvent(event) = self.object(handle)? else {
            return Err(svc::INVALID_HANDLE);
        };
        match core::mem::take(&mut self.events[event].is_signaled) {
            true => Ok(()),
            false => Err(svc::INVALID_STATE),
        }
    }

    fn is_signaled(&self, object: &Object) -> bool {
        match *object {
            Object::Thread(thread) => matches!(self.threads[&thread].state, State::Ended),
            Object::ReadableEvent(event) => self.events[event].is_signaled,
            Object::WritableEvent(_) => false,
        }
    }

    /// Returns what to wait for, or the result if there is no need to wait.
    pub fn begin_wait_for_objects(
        &mut self,
        handles: &[Handle],
        timeout: i64,
    ) -> Result<Wait, Result<usize>> {
        if handles.len() > crate::MAX_WAIT_OBJECTS {
            return Err(Err(svc::OUT_OF_RANGE));
        }
        let objects = handles.iter().map(|&handle| match self.object(handle)? {
            Object::WritableEvent(_) => Err(svc::INVALID_HANDLE),
            object => Ok(object),
        });
        let objects: Vec<_> = objects.collect::<Result<_>>().map_err(Err)?;
        if let Some(index) = objects.iter().position(|object| self.is_signaled(object)) {
            return Err(Ok(index));
        }
        if timeout == 0 {
            return Err(Err(svc::TIMED_OUT));
        }
        let running = self.running;
        if core::mem::take(&mut self.threads.get_mut(&running).unwrap().is_cancelled) {
            return Err(Err(svc::CANCELLED));
        }
        Ok(Wait::Objects(objects))
    }

    pub fn cancel_wait(&mut self, handle: Handle) -> Result {
        let Object::Thread(raw) = self.object(handle)? else {
            return Err(svc::INVALID_HANDLE);
        };
        if self.waits(raw, |wait| matches!(wait, Wait::Objects(_))) {
            self.wake(raw, Err(svc::CANCELLED));
        } else {
            self.threads.get_mut(&raw).unwrap().is_cancelled = true;
        }
        Ok(())
    }

    fn waits(&self, thread: u32, matches: impl FnOnce(&Wait) -> bool) -> bool {
        match &self.threads[&thread].state {
            State::Waiting { wait, .. } => matches(wait),
            _ => false,
        }
    }

    /// Returns the threads whose wait matches, in the order in which the kernel wakes them.
    fn waiters(&self, matches: impl Fn(&Wait) -> bool) -> Vec<u32> {
        let mut waiters: Vec<_> = self
            .threads
            .iter()
            .filter(|(handle, _)| self.waits(**handle, &matches))
            .map(|(handle, thread)| (thread.priority, thread.order, *handle))
            .collect();
        waiters.sort_unstable();
        waiters.into_iter().map(|(.., handle)| handle).collect()
    }

    fn wake(&mut self, thread: u32, outcome: Result<usize>) {
        let order = self.next_order();
        let thread = self.threads.get_mut(&thread).unwrap();
        thread.state = State::Ready;
        thread.order = order;
        thread.outcome = outcome;
    }

    fn wake_waiters_of(&mut self, is_object: impl Fn(&Object) -> bool) {
        let index_in = |wait: &Wait| match wait {
            Wait::Objects(objects) => objects.iter().position(&is_object),
            _ => None,
        };
        for thread in self.waiters(|wait| index_in(wait).is_some()) {
            let State::Waiting { wait, .. } = &self.threads[&thread].state else {
                unreachable!()
            };
            let index = index_in(wait).unwrap();
            self.wake(thread, Ok(index));
        }
    }

    /// Gives a lock to the next thread that waits for it.
    pub fn release_lock(&mut self, tag: &AtomicU32) {
        let waiters = self.waiters(|wait| matches!(wait, Wait::Lock { tag: t } if *t == key(tag)));
        let next = match waiters[..] {
            [] => 0,
            [next] => next,
            [next, ..] => next | WAIT_MASK,
        };
        tag.store(next, SeqCst);
        if let Some(&next) = waiters.first() {
            self.wake(next, Ok(0));
        }
    }

    /// Wakes up to `count` threads that wait on a key, or all if it is not positive. Each of them
    /// gets its lock before it runs.
    pub fn signal_key(&mut self, address: &AtomicU32, count: i32) {
        let is_key = |wait: &Wait| matches!(wait, Wait::Key { key: k, .. } if *k == key(address));
        for thread in self.waiters(is_key).into_iter().take(limit(count)) {
            let State::Waiting {
                wait: Wait::Key { tag, .. },
                ..
            } = self.threads[&thread].state
            else {
                unreachable!()
            };
            // SAFETY: The waiting thread borrows the lock until its call returns.
            let lock = unsafe { &*core::ptr::with_exposed_provenance::<AtomicU32>(tag) };
            if lock.load(SeqCst) == 0 {
                lock.store(thread, SeqCst);
                self.wake(thread, Ok(0));
            } else {
                lock.fetch_or(WAIT_MASK, SeqCst);
                self.threads.get_mut(&thread).unwrap().state = State::Waiting {
                    wait: Wait::Lock { tag },
                    deadline: None,
                };
            }
        }
        if self.waiters(is_key).is_empty() {
            address.store(0, SeqCst);
        }
    }

    pub fn signal_address(
        &mut self,
        address: &AtomicU32,
        kind: SignalType,
        expected: i32,
        count: i32,
    ) -> Result {
        let waiters = self.waiters(|wait| matches!(wait, Wait::Address(a) if *a == key(address)));
        let new = match (kind, waiters.len()) {
            (SignalType::SIGNAL, _) => None,
            (SignalType::SIGNAL_AND_INCREMENT_IF_EQUAL, _) | (_, 0) => Some(expected + 1),
            _ if count <= 0 => Some(expected - 2),
            (_, waiters) if waiters <= limit(count) => Some(expected - 1),
            _ => Some(expected),
        };
        if let Some(new) = new {
            if address.load(SeqCst).cast_signed() != expected {
                return Err(svc::INVALID_STATE);
            }
            address.store(new.cast_unsigned(), SeqCst);
        }
        for thread in waiters.into_iter().take(limit(count)) {
            self.wake(thread, Ok(0));
        }
        Ok(())
    }

    /// Moves time on and ends the waits whose time is up.
    pub fn advance(&mut self, nanoseconds: i64) {
        self.now += nanoseconds;
        let mut late: Vec<_> = self
            .threads
            .iter()
            .filter_map(|(handle, thread)| match thread.state {
                State::Waiting {
                    deadline: Some(deadline),
                    ..
                } if deadline <= self.now => {
                    Some((deadline, thread.priority, thread.order, *handle))
                }
                _ => None,
            })
            .collect();
        late.sort_unstable();
        for (.., thread) in late {
            self.wake(thread, Err(svc::TIMED_OUT));
        }
    }

    fn next_deadline(&self) -> Option<i64> {
        let deadlines = self
            .threads
            .values()
            .filter_map(|thread| match thread.state {
                State::Waiting { deadline, .. } => deadline,
                _ => None,
            });
        deadlines.min()
    }

    /// Returns the thread that should run now. `None` means that all of them wait forever.
    fn pick(&mut self) -> Option<u32> {
        loop {
            let is_ready =
                |thread: &Thread| matches!(thread.state, State::Ready) && !thread.is_paused;
            let mut ready: Vec<_> = self
                .threads
                .iter()
                .filter(|(_, thread)| is_ready(thread))
                .map(|(handle, thread)| (thread.priority, thread.order, *handle))
                .collect();
            if ready.is_empty() {
                let deadline = self.next_deadline()?;
                self.advance((deadline - self.now).max(0));
                continue;
            }
            let index = match &mut self.random {
                Some(random) => random.next_u32() as usize % ready.len(),
                None => 0,
            };
            ready.sort_unstable();
            return Some(ready[index].2);
        }
    }

    /// Puts the current thread behind the other ready ones of its priority.
    pub fn yield_current_thread(&mut self) {
        let order = self.next_order();
        self.threads.get_mut(&self.running).unwrap().order = order;
    }

    fn describe_waits(&self) -> String {
        let waits = self
            .threads
            .iter()
            .map(|(handle, thread)| match &thread.state {
                State::Waiting { wait, .. } => {
                    format!("\n  thread {handle:#x} waits for {wait:x?}")
                }
                state => format!(
                    "\n  thread {handle:#x} is {state:x?}, paused {}",
                    thread.is_paused
                ),
            });
        waits.collect()
    }
}

/// The payload that ends a host thread.
pub struct ThreadEnd;

pub fn key(address: &AtomicU32) -> usize {
    core::ptr::from_ref(address).expose_provenance()
}

fn limit(count: i32) -> usize {
    match count {
        1.. => count as usize,
        _ => usize::MAX,
    }
}

impl Process {
    fn wait_until_running(&self, mut kernel: MutexGuard<'_, Kernel>) {
        let current = crate::current_thread_handle().0;
        loop {
            if kernel.is_over {
                break;
            }
            if kernel.running == current {
                return;
            }
            kernel = self
                .switched
                .wait(kernel)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        // Only the main thread runs on, to end the test.
        if kernel.failure.is_some() && kernel.main == current {
            let failure = kernel.failure.take().unwrap();
            drop(kernel);
            panic::resume_unwind(failure);
        }
        drop(kernel);
        loop {
            std::thread::park();
        }
    }

    /// Returns the kernel, or `None` while the test ends. Calls must not block or switch any more
    /// then.
    pub fn enter_kernel(&self) -> Option<MutexGuard<'_, Kernel>> {
        let kernel = self.lock();
        (!kernel.is_over && !std::thread::panicking()).then_some(kernel)
    }

    /// Lets the next thread run. Returns when it is the turn of this thread again.
    fn switch(&self, mut kernel: MutexGuard<'_, Kernel>) {
        match kernel.pick() {
            Some(next) => {
                if next != kernel.running {
                    kernel.running = next;
                    self.switched.notify_all();
                }
            }
            None => {
                let waits = kernel.describe_waits();
                drop(kernel);
                panic!("every thread waits forever:{waits}");
            }
        }
        self.wait_until_running(kernel);
    }

    /// Lets another thread run if it should run before this one.
    pub fn preempt(&self) {
        if let Some(kernel) = self.enter_kernel() {
            self.switch(kernel);
        }
    }

    /// Lets the other ready threads of the same priority run.
    pub fn yield_thread(&self) {
        if let Some(mut kernel) = self.enter_kernel() {
            // Polling must come to an end, so it takes time.
            kernel.advance(1_000);
            kernel.yield_current_thread();
            self.switch(kernel);
        }
    }

    /// Blocks the current thread. A negative timeout never ends.
    pub fn block(
        &self,
        mut kernel: MutexGuard<'_, Kernel>,
        wait: Wait,
        timeout: i64,
    ) -> Result<usize> {
        let running = kernel.running;
        let order = kernel.next_order();
        let deadline = (timeout >= 0).then(|| kernel.now.saturating_add(timeout));
        let thread = kernel.threads.get_mut(&running).unwrap();
        thread.state = State::Waiting { wait, deadline };
        thread.order = order;
        self.switch(kernel);
        self.lock().threads[&running].outcome
    }

    /// Ends the current thread.
    pub fn exit_thread(&self) -> ! {
        let mut kernel = self.lock();
        kernel.end_current_thread();
        match kernel.pick() {
            Some(next) => {
                kernel.running = next;
                self.switched.notify_all();
            }
            None => {
                let waits = kernel.describe_waits();
                kernel.failure = Some(Box::new(format!("every thread waits forever:{waits}")));
                kernel.is_over = true;
                self.switched.notify_all();
            }
        }
        drop(kernel);
        panic::resume_unwind(Box::new(ThreadEnd))
    }
}
