// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::ptr::NonNull;

use crate::Mutex;

enum Loan {
    Nothing,
    Shared(NonNull<[u8]>),
    Exclusive(NonNull<[u8]>),
}

// SAFETY: The memory is only reachable through the lock of the slot, and bytes can go to any thread.
unsafe impl Send for Loan {}

/// A place where a thread leaves memory for other threads while a call runs.
///
/// Threads of a program outlive the buffers of a request, so they cannot borrow one. With a slot
/// they can still use it without a copy in between: [`lend`](Self::lend) puts the memory into the
/// slot, calls a function that waits for the other threads, and takes the memory back before it
/// returns.
///
/// ```
/// # ams_svc_user::simulation::run(|| {
/// use ams_os::LoanSlot;
/// use ams_os::thread::{ThreadOptions, ThreadStorage};
///
/// static SLOT: LoanSlot = LoanSlot::new();
/// static WORKER: ThreadStorage<0x4000> = ThreadStorage::new();
///
/// let mut buffer = [0; 4];
/// SLOT.lend(&mut buffer, || {
///     let worker = WORKER.spawn(&ThreadOptions::new("Worker", 10), || {
///         SLOT.write(|memory| memory.fill(7));
///     });
///     worker.unwrap().join();
/// });
/// assert_eq!(buffer, [7; 4]);
/// assert!(SLOT.read(|_| ()).is_none());
/// # })
/// ```
pub struct LoanSlot(Mutex<Loan>);

/// Takes the memory back, also when the function panics.
struct TakeBack<'a>(&'a LoanSlot);

impl Drop for TakeBack<'_> {
    fn drop(&mut self) {
        *self.0.0.lock() = Loan::Nothing;
    }
}

impl LoanSlot {
    pub const fn new() -> Self {
        Self(Mutex::new(Loan::Nothing))
    }

    fn lend_during<R>(&self, loan: Loan, f: impl FnOnce() -> R) -> R {
        {
            let mut current = self.0.lock();
            assert!(matches!(*current, Loan::Nothing), "the slot is in use");
            *current = loan;
        }
        let _take_back = TakeBack(self);
        f()
    }

    /// Lets others read and write `memory` until `f` returns.
    ///
    /// # Panics
    ///
    /// Panics if there is memory in the slot already.
    pub fn lend<R>(&self, memory: &mut [u8], f: impl FnOnce() -> R) -> R {
        self.lend_during(Loan::Exclusive(NonNull::from(memory)), f)
    }

    /// Lets others read `memory` until `f` returns.
    ///
    /// # Panics
    ///
    /// Panics if there is memory in the slot already.
    pub fn lend_shared<R>(&self, memory: &[u8], f: impl FnOnce() -> R) -> R {
        self.lend_during(Loan::Shared(NonNull::from(memory)), f)
    }

    /// Calls `f` with the memory, or returns `None` if there is none.
    pub fn read<R>(&self, f: impl FnOnce(&[u8]) -> R) -> Option<R> {
        let loan = self.0.lock();
        match *loan {
            Loan::Nothing => None,
            // SAFETY: The memory is in the slot, so the call that borrows it still runs. It cannot
            // take the memory back before this gives up the lock. The lock also keeps others from
            // writing.
            Loan::Shared(memory) | Loan::Exclusive(memory) => Some(f(unsafe { memory.as_ref() })),
        }
    }

    /// Calls `f` with the memory, or returns `None` if there is none that it may write.
    pub fn write<R>(&self, f: impl FnOnce(&mut [u8]) -> R) -> Option<R> {
        let loan = self.0.lock();
        match *loan {
            Loan::Nothing | Loan::Shared(_) => None,
            // SAFETY: The memory is in the slot, so the call that borrows it exclusively still
            // runs. It cannot take the memory back before this gives up the lock, and nobody else
            // gets a reference until then.
            Loan::Exclusive(mut memory) => Some(f(unsafe { memory.as_mut() })),
        }
    }
}

impl Default for LoanSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for LoanSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoanSlot").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_memory_is_read_only() {
        let slot = LoanSlot::new();
        slot.lend_shared(&[1, 2, 3], || {
            assert_eq!(slot.read(|memory| memory.len()), Some(3));
            assert_eq!(slot.write(|memory| memory.len()), None);
        });
        assert_eq!(slot.read(|memory| memory.len()), None);
    }

    #[test]
    fn a_panic_takes_the_memory_back() {
        let slot = LoanSlot::new();
        let mut memory = [0; 2];
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            slot.lend(&mut memory, || panic!("test"));
        }));
        assert!(result.is_err());
        assert_eq!(slot.write(|memory| memory.len()), None);
        slot.lend(&mut memory, || slot.write(|memory| memory.fill(1)));
        assert_eq!(memory, [1; 2]);
    }

    #[test]
    #[should_panic(expected = "in use")]
    fn holds_one_loan() {
        let slot = LoanSlot::new();
        slot.lend(&mut [0], || slot.lend(&mut [0], || ()));
    }
}
