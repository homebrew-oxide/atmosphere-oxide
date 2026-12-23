// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::marker::PhantomData;

use ams_os::thread::{self, LOWEST_SYSTEM_PRIORITY};

/// Changes the priority of the current thread until it is dropped.
///
/// A larger number is a lower priority. The number is at most [`LOWEST_SYSTEM_PRIORITY`].
#[derive(Debug)]
#[must_use = "the old priority comes back when this is dropped"]
pub struct ScopedThreadPriorityChanger {
    old_priority: i32,
    // Another thread must not drop this, as it would change its own priority.
    not_send: PhantomData<*const ()>,
}

impl ScopedThreadPriorityChanger {
    pub fn absolute(priority: i32) -> Self {
        Self {
            old_priority: thread::current().set_priority(priority.min(LOWEST_SYSTEM_PRIORITY)),
            not_send: PhantomData,
        }
    }

    /// Adds `difference` to the priority.
    pub fn relative(difference: i32) -> Self {
        Self::absolute(thread::current().priority() + difference)
    }

    /// Uses the priority of a session for reads or for writes.
    ///
    /// Sessions have no priorities yet, so the thread keeps the one that it has.
    #[doc(alias = "ScopedThreadPriorityChangerByAccessPriority")]
    pub fn by_access_priority(_mode: AccessMode) -> Self {
        Self::relative(0)
    }
}

impl Drop for ScopedThreadPriorityChanger {
    fn drop(&mut self) {
        thread::current().set_priority(self.old_priority);
    }
}

/// What a thread is about to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessMode {
    Read,
    Write,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_priority_comes_back() {
        ams_svc_user::simulation::run(|| {
            let thread = thread::current();
            let priority = thread.priority();
            {
                let _outer = ScopedThreadPriorityChanger::relative(1);
                assert_eq!(thread.priority(), priority + 1);
                {
                    let _inner = ScopedThreadPriorityChanger::absolute(LOWEST_SYSTEM_PRIORITY + 1);
                    assert_eq!(thread.priority(), LOWEST_SYSTEM_PRIORITY);
                }
                let _write = ScopedThreadPriorityChanger::by_access_priority(AccessMode::Write);
                assert_eq!(thread.priority(), priority + 1);
            }
            assert_eq!(thread.priority(), priority);
        });
    }
}
