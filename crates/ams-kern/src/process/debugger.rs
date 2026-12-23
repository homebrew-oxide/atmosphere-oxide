// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The part of a [`Debug`](crate::debug::Debug) object that belongs to the process,
//! where its threads find it without a reference to the object. They may not have
//! one, because they stop with it, and the object could not end then.

use core::mem;

use ams_kern_core::queue::Queue;
use ams_svc::{ContinueFlag, DebugEventFlag, DebugInfo, ProcessExitReason, SpecificException};

use super::*;
use crate::debug::{EVENTS, Event};

#[derive(Debug)]
pub(super) struct Debugger {
    /// Signaled while there are events, and after the end of the process.
    object: SyncKey,
    has_production_rights: bool,
    /// The state of the process without the debugger.
    old_state: ProcessState,
    flags: ContinueFlag,
    events: Queue,
}

fn is_stopped(scheduler: &Scheduler, thread: ThreadKey) -> bool {
    scheduler.is_suspend_requested(thread, Suspension::DEBUG)
}

impl Process {
    /// Returns whether the debugger only has the rights for production, if the
    /// process has not ended.
    #[doc(alias = "IsForceDebugProd")]
    pub(crate) fn has_production_debugger(&self) -> Result<bool> {
        let mut guard = sched::lock();
        let lifecycle = self.lifecycle.borrow(guard.split().1);
        match &lifecycle.debugger {
            Some(debugger) if lifecycle.state != ProcessState::TERMINATED => {
                Ok(debugger.has_production_rights)
            }
            _ => Err(svc::PROCESS_TERMINATED),
        }
    }

    pub fn is_attached_to_debugger(&self) -> bool {
        let mut guard = sched::lock();
        self.lifecycle.borrow(guard.split().1).debugger.is_some()
    }

    /// Adds an event if there is a debugger.
    fn add_event(&self, scheduler: &mut Scheduler, token: &mut Token, event: Event) {
        let Some(debugger) = &mut self.lifecycle.borrow_mut(token).debugger else {
            return;
        };
        let object = debugger.object;
        let mut events = mem::take(&mut debugger.events);
        // Without memory the debugger misses the event.
        if let Some(pool) = EVENTS.borrow_mut(token) {
            pool.push(&mut events, event);
        }
        if let Some(debugger) = &mut self.lifecycle.borrow_mut(token).debugger {
            debugger.events = events;
        }
        scheduler.set_signaled(object, true);
    }

    fn take_event(&self, token: &mut Token) -> Option<Event> {
        let debugger = self.lifecycle.borrow_mut(token).debugger.as_mut()?;
        let mut events = mem::take(&mut debugger.events);
        let event = EVENTS.borrow_mut(token).as_mut()?.pop(&mut events);
        if let Some(debugger) = &mut self.lifecycle.borrow_mut(token).debugger {
            debugger.events = events;
        }
        event
    }

    /// Stops the process for a debugger, which gets events for everything that is
    /// already there.
    #[doc(alias = "SetDebugObject")]
    pub(crate) fn attach_debugger(&self, object: SyncKey, has_production_rights: bool) -> Result {
        let _state = self.state_lock.lock();
        let threads = self.threads.lock();
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        let lifecycle = self.lifecycle.borrow_mut(token);
        let old_state = lifecycle.state;
        match old_state {
            _ if lifecycle.debugger.is_some() => return Err(svc::BUSY),
            ProcessState::CREATED | ProcessState::RUNNING if has_production_rights => {
                return Err(svc::INVALID_STATE);
            }
            ProcessState::CREATED | ProcessState::RUNNING | ProcessState::CRASHED => {}
            ProcessState::TERMINATING | ProcessState::TERMINATED => {
                return Err(svc::PROCESS_TERMINATED);
            }
            _ => return Err(svc::BUSY),
        }
        lifecycle.debugger = Some(Debugger {
            object,
            has_production_rights,
            old_state,
            flags: ContinueFlag::empty(),
            events: Queue::new(),
        });
        let reason = lifecycle.jit_debug;
        let state = match old_state {
            ProcessState::CREATED => ProcessState::CREATED_ATTACHED,
            _ => ProcessState::DEBUG_BREAK,
        };
        self.change_state(scheduler, token, state);

        let creation = DebugInfo::CreateProcess {
            program_id: self.program.id,
            process_id: self.id(),
            name: self.program.name,
            flags: self.program.flags.bits(),
            user_exception_context_address: self.local_region().0.get(),
        };
        self.add_event(scheduler, token, Event::new(0, creation));
        for thread in threads.iter() {
            scheduler.request_suspend(thread.key(), Suspension::DEBUG);
            let state = scheduler.state(thread.key());
            if matches!(state, RunState::Runnable | RunState::Waiting) {
                thread.debugger.is_attached.store(true, Relaxed);
                self.add_event(scheduler, token, Event::for_new_thread(thread));
            }
        }
        if let Some(event) = reason {
            self.add_event(scheduler, token, event);
        }
        let attached = Event::new(
            0,
            DebugInfo::Exception {
                address: 0,
                specific: SpecificException::Other {
                    kind: DebugException::DEBUGGER_ATTACHED,
                    raw: 0,
                },
            },
        );
        self.add_event(scheduler, token, attached);
        Ok(())
    }

    /// Lets the process continue without the debugger, unless it has crashed.
    #[doc(alias = "ClearDebugObject")]
    pub(crate) fn detach_debugger(&self) {
        let _state = self.state_lock.lock();
        let threads = self.threads.lock();
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        while self.take_event(token).is_some() {}
        let lifecycle = self.lifecycle.borrow_mut(token);
        let Some(debugger) = lifecycle.debugger.take() else {
            return;
        };
        let state = match lifecycle.state {
            ProcessState::CREATED_ATTACHED => ProcessState::CREATED,
            ProcessState::RUNNING_ATTACHED | ProcessState::DEBUG_BREAK => {
                match debugger.old_state {
                    ProcessState::CREATED => ProcessState::RUNNING,
                    state => state,
                }
            }
            state => state,
        };
        self.change_state(scheduler, token, state);
        for thread in threads.iter() {
            thread
                .context()
                .clear_flag(ThreadFlags::HARDWARE_SINGLE_STEP);
            if state == ProcessState::CRASHED {
                scheduler.request_suspend(thread.key(), Suspension::DEBUG);
            } else {
                scheduler.resume(thread.key(), Suspension::DEBUG);
            }
        }
    }

    /// Changes between the states of a process with a debugger that only show
    /// whether it runs.
    #[doc(alias = "SetDebugBreak")]
    #[doc(alias = "SetAttached")]
    fn set_stopped(&self, scheduler: &mut Scheduler, token: &mut Token, is_stopped: bool) {
        let state = self.lifecycle.borrow(token).state;
        let next = match state {
            ProcessState::RUNNING_ATTACHED if is_stopped => ProcessState::DEBUG_BREAK,
            ProcessState::DEBUG_BREAK if !is_stopped => ProcessState::RUNNING_ATTACHED,
            state => state,
        };
        self.change_state(scheduler, token, next);
    }

    /// Returns the next event for the debugger.
    #[doc(alias = "GetDebugEventInfo")]
    pub(crate) fn next_event(&self) -> Result<Event> {
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        let mut event = self.take_event(token).ok_or(svc::NO_EVENT)?;
        let lifecycle = self.lifecycle.borrow(token);
        if let Some(debugger) = &lifecycle.debugger {
            if debugger.events.is_empty() && lifecycle.state != ProcessState::TERMINATED {
                scheduler.set_signaled(debugger.object, false);
            }
            if debugger.has_production_rights {
                event.hide_instruction();
            }
        }
        Ok(event)
    }

    /// Stops all threads for the debugger.
    pub(crate) fn stop_for_debugger(&self) -> Result {
        const NO_THREAD: u64 = -1_i64 as u64;
        const UNKNOWN_THREAD: u64 = -2_i64 as u64;

        let _state = self.state_lock.lock();
        let threads = self.threads.lock();
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        if self.lifecycle.borrow(token).state == ProcessState::TERMINATED {
            return Err(svc::PROCESS_TERMINATED);
        }
        let mut active_thread_ids = [NO_THREAD; NUM_CORES];
        for (core, id) in CoreId::all().zip(&mut active_thread_ids) {
            *id = match scheduler.active_thread(self.key(), core) {
                Ok(key) => thread::at(key.index()).id(),
                Err(svc::NO_THREAD) => NO_THREAD,
                Err(_) => UNKNOWN_THREAD,
            };
        }
        for thread in threads.iter() {
            scheduler.request_suspend(thread.key(), Suspension::DEBUG);
        }
        let info = DebugInfo::Exception {
            address: 0,
            specific: SpecificException::DebuggerBreak { active_thread_ids },
        };
        self.add_event(scheduler, token, Event::new(0, info));
        self.set_stopped(scheduler, token, true);
        Ok(())
    }

    /// Lets the threads continue that the debugger has chosen.
    pub(crate) fn continue_from_debugger(&self, flags: ContinueFlag, thread_ids: &[u64]) -> Result {
        let _state = self.state_lock.lock();
        let threads = self.threads.lock();
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        let lifecycle = self.lifecycle.borrow_mut(token);
        if lifecycle.state == ProcessState::TERMINATED {
            return Err(svc::PROCESS_TERMINATED);
        }
        if let Some(debugger) = &mut lifecycle.debugger {
            if !debugger.events.is_empty() {
                return Err(svc::BUSY);
            }
            debugger.flags = flags;
        }
        lifecycle.jit_debug = None;
        for thread in threads.iter() {
            let is_named = thread_ids.contains(&thread.id());
            let continues = flags.contains(ContinueFlag::CONTINUE_ALL)
                || is_named != flags.contains(ContinueFlag::CONTINUE_OTHERS);
            if continues {
                if flags.contains(ContinueFlag::EXCEPTION_HANDLED) {
                    thread.debugger.is_exception_handled.store(true, Relaxed);
                }
                scheduler.resume(thread.key(), Suspension::DEBUG);
            }
        }
        let is_any_stopped = threads
            .iter()
            .any(|thread| is_stopped(scheduler, thread.key()));
        self.set_stopped(scheduler, token, is_any_stopped);
        Ok(())
    }

    /// Stops the current process and tells its debugger why. When this returns, the
    /// debugger has let the thread continue, and the result for an exception is
    /// what it has decided.
    #[doc(alias = "ProcessDebugEvent")]
    pub(crate) fn report_event(&self, event: Event) -> Result {
        let current = thread::current();
        let is_exception = matches!(event.info, DebugInfo::Exception { .. });
        loop {
            let _state = self.state_lock.lock();
            let threads = self.threads.lock();
            let mut guard = sched::lock();
            let (scheduler, token) = guard.split();
            if current.status().is_termination_requested() {
                return Ok(());
            }
            let Some(debugger) = &self.lifecycle.borrow(token).debugger else {
                return Ok(());
            };
            let is_wanted = debugger
                .flags
                .contains(ContinueFlag::ENABLE_EXCEPTION_EVENT);
            if is_exception {
                current.debugger.is_exception_handled.store(false, Relaxed);
                if !is_wanted {
                    return Err(svc::NOT_HANDLED);
                }
            }
            if scheduler.is_suspended(current.key()) {
                continue;
            }
            for thread in threads.iter() {
                scheduler.request_suspend(thread.key(), Suspension::DEBUG);
            }
            self.add_event(scheduler, token, event);
            self.set_stopped(scheduler, token, true);
            break;
        }
        // The thread stops above, so this is what happened in the meantime.
        let is_handled = current.debugger.is_exception_handled.load(Relaxed);
        if is_exception
            && (is_handled
                || current.status().is_termination_requested()
                || !self.is_attached_to_debugger())
        {
            return Err(svc::STOP_PROCESSING_EXCEPTION);
        }
        Ok(())
    }

    #[doc(alias = "OnExitProcess")]
    #[doc(alias = "OnTerminateProcess")]
    pub(super) fn report_end(&self, reason: ProcessExitReason) {
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        let event = Event {
            flags: DebugEventFlag::empty(),
            thread_id: 0,
            info: DebugInfo::ExitProcess { reason },
        };
        self.add_event(scheduler, token, event);
    }

    /// Tells the debugger that the process has ended.
    pub(super) fn signal_debugger(&self, scheduler: &mut Scheduler, token: &Token) {
        if let Some(debugger) = &self.lifecycle.borrow(token).debugger {
            scheduler.set_signaled(debugger.object, true);
        }
    }

    /// Stops the process until a debugger attaches, if it wants that. Returns
    /// false if it shall end instead.
    #[doc(alias = "EnterJitDebug")]
    pub fn enter_jit_debug(&self, event: Event) -> bool {
        let flag = CreateProcessParameterFlag::ENABLE_JIT_DEBUG;
        if !self.program.flags.contains(flag) {
            return false;
        }
        let this = thread::current();
        loop {
            let _state = self.state_lock.lock();
            let threads = self.threads.lock();
            let mut guard = sched::lock();
            let (scheduler, token) = guard.split();
            let lifecycle = self.lifecycle.borrow(token);
            if lifecycle.debugger.is_some() {
                return true;
            }
            if this.status().is_termination_requested()
                || !matches!(
                    lifecycle.state,
                    ProcessState::RUNNING | ProcessState::CRASHED
                )
            {
                return false;
            }
            if scheduler.is_suspended(this.key()) {
                continue;
            }
            for thread in threads.iter() {
                scheduler.request_suspend(thread.key(), Suspension::DEBUG);
            }
            self.change_state(scheduler, token, ProcessState::CRASHED);
            self.lifecycle.borrow_mut(token).jit_debug = Some(event);
            break;
        }
        // The thread stops above, so this is what happened in the meantime.
        matches!(
            self.state(),
            ProcessState::RUNNING
                | ProcessState::RUNNING_ATTACHED
                | ProcessState::CRASHED
                | ProcessState::DEBUG_BREAK
        )
    }
}
