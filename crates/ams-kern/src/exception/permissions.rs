// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Which calls a thread can make in which situation.
//!
//! `process` is always the set of the process, and `thread` what the thread could
//! call until now.

use ams_kern_core::capabilities::SvcSet;
use ams_svc::SvcId;

fn has(calls: &SvcSet, id: SvcId) -> bool {
    calls.contains(id as u32)
}

/// Returns the calls for a new thread.
pub fn for_thread(process: &SvcSet) -> SvcSet {
    unpinned(process, &SvcSet::EMPTY)
}

/// Returns the calls for a thread that has asked not to be interrupted, but was.
/// All it can do is to say that it is ready.
#[doc(alias = "SetPinnedSvcPermissions")]
pub fn pinned(process: &SvcSet, thread: &SvcSet) -> SvcSet {
    let mut calls = SvcSet::EMPTY;
    calls.set(
        SvcId::SynchronizePreemptionState,
        has(process, SvcId::SynchronizePreemptionState),
    );
    if has(thread, SvcId::ReturnFromException) {
        calls.set(SvcId::ReturnFromException, true);
        calls.set(SvcId::GetInfo, has(process, SvcId::GetInfo));
    }
    calls
}

#[doc(alias = "SetUnpinnedSvcPermissions")]
pub fn unpinned(process: &SvcSet, thread: &SvcSet) -> SvcSet {
    let mut calls = *process;
    calls.set(SvcId::SynchronizePreemptionState, false);
    if !has(thread, SvcId::ReturnFromException) {
        calls.set(SvcId::ReturnFromException, false);
    }
    calls
}

/// Returns the calls for a thread that handles an exception of its process.
#[doc(alias = "SetUsermodeExceptionSvcPermissions")]
pub fn in_exception(process: &SvcSet, thread: &SvcSet) -> SvcSet {
    let mut calls = *thread;
    for id in [SvcId::ReturnFromException, SvcId::GetInfo] {
        if has(process, id) {
            calls.set(id, true);
        }
    }
    calls
}

#[doc(alias = "ClearUsermodeExceptionSvcPermissions")]
pub fn after_exception(thread: &SvcSet, is_pinned: bool) -> SvcSet {
    let mut calls = *thread;
    calls.set(SvcId::ReturnFromException, false);
    if is_pinned {
        calls.set(SvcId::GetInfo, false);
    }
    calls
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_threads_can_only_give_up_their_core() {
        let mut process = SvcSet::EMPTY;
        for id in [
            SvcId::SynchronizePreemptionState,
            SvcId::ReturnFromException,
            SvcId::GetInfo,
            SvcId::SleepThread,
        ] {
            process.set(id, true);
        }
        let allowed = |calls: &SvcSet| {
            [
                SvcId::SynchronizePreemptionState,
                SvcId::ReturnFromException,
                SvcId::GetInfo,
                SvcId::SleepThread,
            ]
            .map(|id| has(calls, id))
        };

        let thread = for_thread(&process);
        assert_eq!(allowed(&thread), [false, false, true, true]);
        let handler = in_exception(&process, &thread);
        assert_eq!(allowed(&handler), [false, true, true, true]);
        let pinned_handler = pinned(&process, &handler);
        assert_eq!(allowed(&pinned_handler), [true, true, true, false]);
        let back = after_exception(&pinned_handler, true);
        assert_eq!(allowed(&back), [true, false, false, false]);
        assert_eq!(allowed(&pinned(&process, &thread)), allowed(&back));
        assert_eq!(unpinned(&process, &back), thread);
        assert_eq!(unpinned(&process, &pinned_handler), handler);
    }

    #[test]
    fn processes_get_nothing_that_they_may_not_call() {
        let none = SvcSet::EMPTY;
        assert_eq!(pinned(&none, &none), none);
        assert_eq!(in_exception(&none, &none), none);
    }
}
