// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Starting, suspending, moving and ending threads.

use ams_results::{Error, Result, svc};
use ams_svc::{IDEAL_CORE_NO_UPDATE, ThreadActivity};

use super::wait::{ParkKey, Wait};
use super::{
    Cores, Dpc, ProcessKey, RawState, Relaxed, RunState, Scheduler, Suspension, SyncKey, ThreadKey,
    Timeout,
};
use crate::arena::Index;
use crate::cpu::{CoreId, CoreMask, Priority};

/// How far an operation came that may need more than one attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Progress {
    Done,
    /// Release the lock and try again.
    Retry,
}

impl Scheduler {
    /// Returns the state of a thread, without whether it is suspended.
    #[doc(alias = "GetState")]
    pub fn state(&self, thread: ThreadKey) -> RunState {
        let thread = self.threads.at(self.threads.locate(thread));
        thread.raw_state.state()
    }

    /// Lets a new thread run.
    ///
    /// The caller increments the number of running threads of the process and
    /// keeps the thread alive before it releases the lock.
    #[doc(alias = "KThread::Run")]
    pub fn start_thread(&mut self, thread: ThreadKey) -> Result<Progress> {
        let index = self.threads.locate(thread);
        let current = self.current();
        self.check_not_terminating(index)?;
        self.check_not_terminating(current)?;
        if self.threads.at(index).raw_state.state() != RunState::Initialized {
            return Err(svc::INVALID_STATE);
        }
        if !self.threads.at(current).suspension().is_empty() {
            self.update_state(current);
            return Ok(Progress::Retry);
        }
        self.update_state(index);
        self.set_state(index, RunState::Runnable);
        Ok(Progress::Done)
    }

    /// Suspends a thread, as soon as it has no lock of the kernel.
    pub fn request_suspend(&mut self, thread: ThreadKey, kind: Suspension) {
        let index = self.threads.locate(thread);
        self.threads.at_mut(index).suspend_requested |= kind;
        self.try_suspend(index);
    }

    pub fn is_suspend_requested(&self, thread: ThreadKey, kind: Suspension) -> bool {
        let index = self.threads.locate(thread);
        self.threads.at(index).is_suspend_requested(kind)
    }

    /// Returns the reasons for which a thread shall not run.
    #[doc(alias = "GetSuspendFlags")]
    pub fn requested_suspension(&self, thread: ThreadKey) -> Suspension {
        self.threads
            .at(self.threads.locate(thread))
            .suspend_requested
    }

    /// Takes back one reason for which a thread is suspended.
    pub fn resume(&mut self, thread: ThreadKey, kind: Suspension) {
        let index = self.threads.locate(thread);
        self.threads.at_mut(index).suspend_requested -= kind;
        self.update_state(index);
    }

    /// Lets every thread continue that was started before the kernel was ready.
    #[doc(alias = "ResumeThreadsSuspendedForInit")]
    pub fn resume_all(&mut self, kind: Suspension) {
        for slot in 0..self.threads.capacity() {
            let found = self.threads.iter().find(|(key, _)| key.index() == slot);
            if let Some(key) = found.map(|(key, _)| key) {
                self.resume(key, kind);
            }
        }
    }

    pub(super) fn try_suspend(&mut self, index: Index) {
        if self.threads.at(index).kernel_waiters == 0 {
            self.update_state(index);
        }
    }

    /// Lets a suspended thread run until it releases the locks of the kernel for
    /// which others wait.
    #[doc(alias = "ContinueIfHasKernelWaiters")]
    pub(super) fn continue_if_needed(&mut self, index: Index) {
        let thread = self.threads.at(index);
        if thread.kernel_waiters > 0 {
            let state = RawState::new(thread.raw_state.state(), Suspension::empty());
            self.set_raw_state(index, state);
        }
    }

    /// Pauses a thread or lets it continue.
    ///
    /// If it is paused, [`Scheduler::wait_paused`] tells when it really stopped.
    #[doc(alias = "SetActivity")]
    pub fn set_activity(&mut self, thread: ThreadKey, activity: ThreadActivity) -> Result {
        if !matches!(self.state(thread), RunState::Waiting | RunState::Runnable) {
            return Err(svc::INVALID_STATE);
        }
        let is_paused = self.is_suspend_requested(thread, Suspension::THREAD);
        match activity {
            ThreadActivity::PAUSED if !is_paused => {
                self.request_suspend(thread, Suspension::THREAD);
            }
            ThreadActivity::RUNNABLE if is_paused => self.resume(thread, Suspension::THREAD),
            ThreadActivity::PAUSED | ThreadActivity::RUNNABLE => return Err(svc::INVALID_STATE),
            _ => return Err(svc::INVALID_ENUM_VALUE),
        }
        Ok(())
    }

    /// Checks whether a paused thread still runs. If it is pinned, the current
    /// thread waits until it is not.
    pub fn wait_paused(&mut self, thread: ThreadKey) -> Result<Progress> {
        let index = self.threads.locate(thread);
        if self.check_not_terminating(index).is_err() {
            return Ok(Progress::Done);
        }
        if self.threads.at(index).is_pinned {
            return self.wait_unpinned(index);
        }
        Ok(match self.core_running(index) {
            Some(_) => Progress::Retry,
            None => Progress::Done,
        })
    }

    /// Returns whether a thread has stopped and cannot continue before the lock is
    /// released.
    pub fn is_stopped(&self, thread: ThreadKey) -> bool {
        let index = self.threads.locate(thread);
        !self.is_runnable(index) && self.core_running(index).is_none()
    }

    /// Checks whether a thread runs on a core that is not in its affinity mask
    /// anymore. If it is pinned there, the current thread waits until it is not.
    pub fn wait_migrated(&mut self, thread: ThreadKey, affinity: CoreMask) -> Result<Progress> {
        let index = self.threads.locate(thread);
        if self.check_not_terminating(index).is_err() {
            return Ok(Progress::Done);
        }
        match self.core_running(index) {
            Some(core) if !affinity.contains(core) => {
                if self.threads.at(index).is_pinned {
                    self.wait_unpinned(index)
                } else {
                    Ok(Progress::Retry)
                }
            }
            _ => Ok(Progress::Done),
        }
    }

    fn wait_unpinned(&mut self, pinned: Index) -> Result<Progress> {
        let _ = self.park(ParkKey::unpinned(pinned), Timeout::Forever, false)?;
        Ok(Progress::Done)
    }

    /// Returns the virtual cores that a process chose for a thread: the ideal
    /// one and the mask.
    #[doc(alias = "GetCoreMask")]
    pub fn core_mask(&self, thread: ThreadKey) -> (i32, u64) {
        let thread = self.threads.at(self.threads.locate(thread));
        (thread.virtual_ideal_core, thread.status.virtual_affinity())
    }

    /// Returns the physical cores that a process chose for a thread, even if
    /// migration is disabled now.
    #[doc(alias = "GetPhysicalCoreMask")]
    pub fn physical_core_mask(&self, thread: ThreadKey) -> (Option<CoreId>, CoreMask) {
        let thread = self.threads.at(self.threads.locate(thread));
        let cores = if thread.migration_disables == 0 {
            thread.cores
        } else {
            thread.original_cores
        };
        (cores.ideal, cores.affinity)
    }

    /// Changes the cores of a thread. Returns the physical ones, for
    /// [`Scheduler::wait_migrated`].
    #[doc(alias = "SetCoreMask")]
    pub fn set_core_mask(
        &mut self,
        thread: ThreadKey,
        ideal_core: i32,
        affinity: u64,
    ) -> Result<CoreMask> {
        let index = self.threads.locate(thread);
        let entry = self.threads.at_mut(index);
        if ideal_core != IDEAL_CORE_NO_UPDATE {
            entry.virtual_ideal_core = ideal_core;
        } else if !usize::try_from(entry.virtual_ideal_core)
            .is_ok_and(|core| affinity & 1 << core != 0)
        {
            // This includes threads without an ideal core.
            return Err(svc::INVALID_COMBINATION);
        }
        entry.status.virtual_affinity.store(affinity, Relaxed);

        let cores = Cores {
            ideal: usize::try_from(entry.virtual_ideal_core)
                .ok()
                .and_then(CoreId::from_virtual),
            affinity: CoreMask::from_virtual(affinity),
        };
        if entry.migration_disables == 0 {
            self.apply_cores(index, cores);
        } else {
            entry.original_cores = cores;
        }
        Ok(cores.affinity)
    }

    /// Changes the physical cores, and moves the thread if it has to leave its
    /// core.
    fn apply_cores(&mut self, index: Index, cores: Cores) {
        let thread = self.threads.at_mut(index);
        let old = core::mem::replace(&mut thread.cores, cores);
        if old.affinity == cores.affinity {
            return;
        }
        let old_core = thread.core;
        if old_core.is_some_and(|core| !cores.affinity.contains(core)) {
            thread.set_core(cores.fallback());
        }
        self.affinity_changed(index, old.affinity, old_core);
    }

    /// Keeps the current thread on its core until
    /// [`Scheduler::enable_core_migration`]. Calls can be nested.
    pub fn disable_core_migration(&mut self) {
        let index = self.current();
        let thread = self.threads.at_mut(index);
        thread.migration_disables += 1;
        if thread.migration_disables == 1 {
            thread.original_cores = thread.cores;
            let core = thread.status.current_core();
            self.apply_cores(
                index,
                Cores {
                    ideal: Some(core),
                    affinity: CoreMask::only(core),
                },
            );
        }
    }

    pub fn enable_core_migration(&mut self) {
        let index = self.current();
        let thread = self.threads.at_mut(index);
        thread.migration_disables -= 1;
        if thread.migration_disables == 0 {
            let cores = thread.original_cores;
            self.apply_cores(index, cores);
        }
    }

    /// Makes the current thread the only one of its process on this core.
    /// Returns false if it has to terminate instead.
    #[doc(alias = "PinCurrentThread")]
    pub fn pin_current_thread(&mut self) -> bool {
        let index = self.current();
        if self.check_not_terminating(index).is_err() {
            return false;
        }
        let thread = self.threads.at_mut(index);
        let core = thread.status.current_core();
        thread.is_pinned = true;
        thread.status.is_pinned.store(true, Relaxed);
        thread.migration_disables += 1;
        thread.original_cores = thread.cores;
        let old_core = thread.core;
        thread.set_core(Some(core));
        thread.cores = Cores {
            ideal: Some(core),
            affinity: CoreMask::only(core),
        };
        let old_affinity = thread.original_cores.affinity;
        if old_core != Some(core) || old_affinity != CoreMask::only(core) {
            self.affinity_changed(index, old_affinity, old_core);
        }

        let process = self
            .process_of(index)
            .expect("only threads of a process are pinned");
        process.pinned_threads[core.index()] = Some(index);
        let highest = process.highest_priority.raised();
        let thread = self.threads.at_mut(index);
        thread.base_priority_on_unpin = thread.base_priority;
        thread.base_priority = thread.base_priority.min(highest);
        thread.suspend_allowed -= Suspension::THREAD;
        self.restore_priority(index);
        self.update_state(index);
        self.is_update_needed = true;
        true
    }

    #[doc(alias = "UnpinCurrentThread")]
    pub fn unpin_current_thread(&mut self) {
        self.unpin(self.current());
    }

    fn unpin(&mut self, index: Index) {
        let thread = self.threads.at_mut(index);
        thread.is_pinned = false;
        thread.status.is_pinned.store(false, Relaxed);
        thread.migration_disables -= 1;
        thread.base_priority = thread.base_priority_on_unpin;
        let cores = thread.original_cores;
        self.apply_cores(index, cores);
        self.restore_priority(index);
        if self.check_not_terminating(index).is_ok() {
            self.threads.at_mut(index).suspend_allowed |= Suspension::THREAD;
            self.update_state(index);
        }
        self.unpark_all(ParkKey::unpinned(index), Ok(()));

        if let Some(process) = self.process_of(index) {
            for pinned in &mut process.pinned_threads {
                if *pinned == Some(index) {
                    *pinned = None;
                }
            }
        }
        self.is_update_needed = true;
    }

    #[doc(alias = "GetPinnedThread")]
    pub fn pinned_thread(&self, process: ProcessKey, core: CoreId) -> Option<ThreadKey> {
        let process = self.processes.at(self.processes.locate(process));
        process.pinned_threads[core.index()].map(|index| self.threads.id(index))
    }

    pub fn set_base_priority(&mut self, thread: ThreadKey, priority: Priority) {
        let index = self.threads.locate(thread);
        let thread = self.threads.at_mut(index);
        let priority = if thread.status.termination_requested.load(Relaxed) {
            priority.min(Priority::TERMINATING)
        } else {
            priority
        };
        if thread.is_pinned {
            thread.base_priority_on_unpin = priority;
        } else {
            thread.base_priority = priority;
        }
        self.restore_priority(index);
    }

    /// Makes the current thread run only if nothing else does.
    #[doc(alias = "SetPriorityToIdle")]
    pub fn become_idle(&mut self) {
        let index = self.current();
        let thread = self.threads.at_mut(index);
        let old = thread.priority;
        thread.priority = Priority::IDLE;
        thread.base_priority = Priority::IDLE;
        self.priority_changed(index, old);
    }

    /// Asks a thread to end. Returns its state, which is
    /// [`RunState::Terminated`] if it never ran.
    #[doc(alias = "RequestTerminate")]
    pub fn request_terminate(&mut self, thread: ThreadKey) -> RunState {
        let index = self.threads.locate(thread);
        let status = self.threads.at(index).status;
        if status.termination_requested.swap(true, Relaxed) {
            return self.state(thread);
        }
        if self.state(thread) == RunState::Initialized {
            let ended = RawState::new(RunState::Terminated, Suspension::empty());
            self.set_raw_state(index, ended);
            return RunState::Terminated;
        }

        status.add_dpc(Dpc::TERMINATING);
        if self.threads.at(index).is_pinned {
            self.unpin(index);
        }
        if !self.threads.at(index).suspension().is_empty() {
            self.threads.at_mut(index).suspend_allowed = Suspension::empty();
            self.update_state(index);
        }
        let entry = self.threads.at_mut(index);
        if entry.base_priority > Priority::TERMINATING {
            entry.base_priority = Priority::TERMINATING;
            self.restore_priority(index);
        }
        match self.state(thread) {
            RunState::Runnable => {
                let own = self.threads.at(self.current()).status.current_core();
                let cores = self.threads.at(index).cores.affinity.without(own);
                self.terminate_cores = self.terminate_cores | cores;
            }
            RunState::Waiting => self.cancel_wait(index, svc::TERMINATION_REQUESTED),
            _ => {}
        }
        self.state(thread)
    }

    /// Ends the current thread. It stops when the lock is released, and its
    /// object is not signaled before [`Scheduler::finish_exit`].
    #[doc(alias = "StartTermination")]
    pub fn exit_current_thread(&mut self) {
        let index = self.current();
        let key = self.threads.id(index);
        self.threads.at_mut(index).suspend_allowed = Suspension::empty();
        self.update_state(index);
        if let Some(process) = self.threads.at(index).process {
            self.release_user_exception(process, key);
            if self.threads.at(index).is_pinned {
                self.unpin(index);
            }
        }
        self.set_state(index, RunState::Terminated);
        if let Some(process) = self.process_of(index) {
            for running in &mut process.running_threads {
                if running.thread == Some(key) {
                    running.thread = None;
                }
            }
        }
        self.clear_previous_thread(key);
        self.threads.at(index).status.add_dpc(Dpc::TERMINATED);
    }

    /// Signals the object of a thread that no core runs anymore.
    #[doc(alias = "FinishTermination")]
    pub fn finish_exit(&mut self, thread: ThreadKey) {
        let object = self.thread_object(thread);
        self.set_signaled(object, true);
    }

    /// Returns true if the thread is waiting for `object`, among others.
    pub fn is_waiting_for(&self, thread: ThreadKey, object: SyncKey) -> bool {
        let index = self.threads.locate(thread);
        let object = self.objects.locate(object);
        let Wait::Objects { count } = self.threads.at(index).wait else {
            return false;
        };
        self.waits_for(index, count, object)
    }

    /// Ends the wait of a thread, for a debugger that lets it continue with an
    /// error.
    pub fn abort_wait(&mut self, thread: ThreadKey, error: Error) {
        self.cancel_wait(self.threads.locate(thread), error);
    }
}
