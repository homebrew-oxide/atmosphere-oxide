// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A value in a `static` that several owners share.

#![allow(unsafe_code)]

use core::cell::UnsafeCell;
use core::fmt;
use core::mem::MaybeUninit;
use core::ops::Deref;
use core::sync::atomic::{AtomicU32, Ordering};

/// There is no value, and anyone may put one here.
const FREE: u32 = 0;

/// There is no value yet or no longer, and one thread works on that.
const RESERVED: u32 = u32::MAX;

pub(crate) struct Slot<T> {
    references: AtomicU32,
    value: UnsafeCell<MaybeUninit<T>>,
}

// SAFETY: A slot only gives out shared references to the value, and it drops the value on whichever
// thread has the last reference. The bounds allow both.
unsafe impl<T: Send + Sync> Sync for Slot<T> {}

/// The right to put a value into a slot.
pub(crate) struct Reservation<T: 'static>(&'static Slot<T>);

/// One of the owners of a value. The last one drops it.
pub(crate) struct Shared<T: 'static>(&'static Slot<T>);

impl<T> Slot<T> {
    pub const fn new() -> Self {
        Self {
            references: AtomicU32::new(FREE),
            value: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    /// Returns `None` if the slot is in use.
    pub fn reserve(&'static self) -> Option<Reservation<T>> {
        self.references
            .compare_exchange(FREE, RESERVED, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| Reservation(self))
    }

    pub fn is_free(&self) -> bool {
        self.references.load(Ordering::Relaxed) == FREE
    }
}

impl<T> Reservation<T> {
    pub fn fill(self, value: T) -> Shared<T> {
        let slot = self.0;
        core::mem::forget(self);
        // SAFETY: The reservation makes this thread the only user of the value.
        unsafe { slot.value.get().write(MaybeUninit::new(value)) };
        slot.references.store(1, Ordering::Release);
        Shared(slot)
    }
}

impl<T> Drop for Reservation<T> {
    fn drop(&mut self) {
        self.0.references.store(FREE, Ordering::Release);
    }
}

impl<T> Shared<T> {
    fn as_ptr(&self) -> *mut T {
        self.0.value.get().cast()
    }
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        let previous = self.0.references.fetch_add(1, Ordering::Relaxed);
        // Wrapping would drop a value that is in use.
        assert!(previous < RESERVED / 2, "too many references");
        Self(self.0)
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: The value is there as long as it has an owner, and nothing changes it meanwhile.
        unsafe { &*self.as_ptr() }
    }
}

impl<T> Drop for Shared<T> {
    fn drop(&mut self) {
        let references = &self.0.references;
        // The slot must not become free before the value is gone.
        let result = references.try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
            Some(if count == 1 { RESERVED } else { count - 1 })
        });
        if result == Ok(1) {
            // SAFETY: This was the last owner, and nobody takes the slot while it is reserved.
            unsafe { self.as_ptr().drop_in_place() };
            references.store(FREE, Ordering::Release);
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Shared<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_owner_drops_the_value() {
        static DROPS: AtomicU32 = AtomicU32::new(0);
        struct Value(u32);
        impl Drop for Value {
            fn drop(&mut self) {
                DROPS.fetch_add(1, Ordering::Relaxed);
            }
        }
        static SLOT: Slot<Value> = Slot::new();

        drop(SLOT.reserve().unwrap());
        let first = SLOT.reserve().unwrap().fill(Value(5));
        assert!(SLOT.reserve().is_none() && !SLOT.is_free());
        let second = first.clone();
        drop(first);
        assert_eq!(((*second).0, DROPS.load(Ordering::Relaxed)), (5, 0));
        drop(second);
        assert_eq!(DROPS.load(Ordering::Relaxed), 1);
        assert!(SLOT.is_free());
    }
}
