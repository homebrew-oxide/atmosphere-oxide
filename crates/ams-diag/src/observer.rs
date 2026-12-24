// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::Mutex;

/// A function for a list of observers, and its place in the list. It has to be in a `static`.
#[doc(alias("LogObserverHolder", "AbortObserverHolder", "SdkAbortObserverHolder"))]
#[derive(Debug)]
pub struct Observer<F: 'static> {
    callback: F,
    link: Mutex<Link<F>>,
}

#[derive(Debug)]
struct Link<F: 'static> {
    next: Option<&'static Observer<F>>,
    is_registered: bool,
}

impl<F> Observer<F> {
    #[doc(alias(
        "InitializeLogObserverHolder",
        "InitializeAbortObserverHolder",
        "InitializeSdkAbortObserverHolder"
    ))]
    #[must_use]
    pub const fn new(callback: F) -> Self {
        Self {
            callback,
            link: Mutex::new(Link {
                next: None,
                is_registered: false,
            }),
        }
    }

    fn next(&self) -> Option<&'static Self> {
        self.link.lock().next
    }
}

/// Observers in the order of their registration.
#[doc(alias = "ObserverManager")]
pub struct ObserverList<F: 'static>(Mutex<Option<&'static Observer<F>>>);

impl<F: Copy> ObserverList<F> {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// Adds an observer to the end. Returns whether it was not in a list before.
    pub fn register(&self, observer: &'static Observer<F>) -> bool {
        let mut first = self.0.lock();
        {
            let mut link = observer.link.lock();
            if link.is_registered {
                return false;
            }
            *link = Link {
                next: None,
                is_registered: true,
            };
        }
        let last = core::iter::successors(*first, |observer| observer.next()).last();
        match last {
            Some(last) => last.link.lock().next = Some(observer),
            None => *first = Some(observer),
        }
        true
    }

    /// Removes an observer. Returns whether it was in the list.
    pub fn unregister(&self, observer: &'static Observer<F>) -> bool {
        let mut first = self.0.lock();
        let is_same = |next: Option<&'static Observer<F>>| {
            next.is_some_and(|next| core::ptr::eq(next, observer))
        };
        if is_same(*first) {
            *first = observer.next();
        } else {
            let mut observers = core::iter::successors(*first, |observer| observer.next());
            let Some(before) = observers.find(|before| is_same(before.next())) else {
                return false;
            };
            before.link.lock().next = observer.next();
        }
        // The link stays, because another thread may be on the way through the list.
        observer.link.lock().is_registered = false;
        true
    }

    /// Calls `call` with every observer. The list is not locked meanwhile, so that an observer can
    /// change it.
    pub fn for_each(&self, call: impl FnMut(F)) {
        let first = *self.0.lock();
        core::iter::successors(first, |observer| observer.next())
            .map(|observer| observer.callback)
            .for_each(call);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec::Vec;

    use super::*;

    type List = ObserverList<u32>;

    fn values(list: &List) -> Vec<u32> {
        let mut values = Vec::new();
        list.for_each(|value| values.push(value));
        values
    }

    #[test]
    fn observers_keep_their_order() {
        static OBSERVERS: [Observer<u32>; 3] =
            [Observer::new(1), Observer::new(2), Observer::new(3)];
        static LIST: List = ObserverList::new();

        let [first, second, third] = &OBSERVERS;
        assert!(values(&LIST).is_empty());
        for observer in &OBSERVERS {
            assert!(LIST.register(observer));
        }
        assert_eq!(values(&LIST), [1, 2, 3]);
        assert!(!LIST.register(second));
        assert_eq!(values(&LIST), [1, 2, 3]);

        assert!(LIST.unregister(second));
        assert!(!LIST.unregister(second));
        assert_eq!(values(&LIST), [1, 3]);
        assert!(LIST.register(second));
        assert_eq!(values(&LIST), [1, 3, 2]);
        assert!(LIST.unregister(first));
        assert!(LIST.unregister(second));
        assert!(LIST.unregister(third));
        assert!(values(&LIST).is_empty());
        assert!(LIST.register(third));
        assert_eq!(values(&LIST), [3]);
    }

    #[test]
    fn observers_can_remove_themselves() {
        static OBSERVERS: [Observer<u32>; 3] =
            [Observer::new(0), Observer::new(1), Observer::new(2)];
        static LIST: List = ObserverList::new();

        for observer in &OBSERVERS {
            LIST.register(observer);
        }
        let mut called = Vec::new();
        LIST.for_each(|index| {
            assert!(LIST.unregister(&OBSERVERS[index as usize]));
            called.push(index);
        });
        assert_eq!(called, [0, 1, 2]);
        assert!(values(&LIST).is_empty());
    }
}
