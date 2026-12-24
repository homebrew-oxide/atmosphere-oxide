// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::{fmt, panic::Location};

use ams_os::Mutex;
use ams_results::Error;

use crate::observer::{Observer, ObserverList};

/// Why a program aborts.
#[doc(alias = "SdkAbortInfo")]
#[derive(Clone, Copy, Debug)]
pub struct AbortInfo<'a> {
    pub message: fmt::Arguments<'a>,
    /// Where the panic is in the code.
    pub location: Option<&'a Location<'a>>,
    /// The error that caused the panic, if it was one.
    pub result: Option<Error>,
}

/// Gets the reason when the program aborts.
///
/// It runs on the thread with the panic, which may hold any lock. If the observer panics too, the
/// program ends at once.
#[doc(alias = "SdkAbortObserver")]
pub type AbortObserver = Observer<fn(&AbortInfo<'_>)>;

static OBSERVERS: ObserverList<fn(&AbortInfo<'_>)> = ObserverList::new();
static SDK_OBSERVERS: ObserverList<fn(&AbortInfo<'_>)> = ObserverList::new();
static DEFAULT: Mutex<bool> = Mutex::new(true);

/// Adds an observer for panics. They are called in the order of their registration, after the
/// message of the panic is printed.
///
/// # Panics
///
/// Panics if the observer is registered already.
#[doc(alias = "RegisterAbortObserver")]
pub fn register_abort_observer(observer: &'static AbortObserver) {
    let is_new = OBSERVERS.register(observer);
    assert!(is_new, "the observer is registered already");
}

/// Removes an observer.
///
/// # Panics
///
/// Panics if [`register_abort_observer`] did not add it.
#[doc(alias = "UnregisterAbortObserver")]
pub fn unregister_abort_observer(observer: &'static AbortObserver) {
    let was_registered = OBSERVERS.unregister(observer);
    assert!(was_registered, "the observer is not registered");
}

/// Adds an observer that is called after those of [`register_abort_observer`]. This is for
/// libraries, which should not come before the program.
///
/// # Panics
///
/// Panics if the observer is registered already.
#[doc(alias = "RegisterSdkAbortObserver")]
pub fn register_sdk_abort_observer(observer: &'static AbortObserver) {
    let is_new = SDK_OBSERVERS.register(observer);
    assert!(is_new, "the observer is registered already");
}

/// Removes an observer.
///
/// # Panics
///
/// Panics if [`register_sdk_abort_observer`] did not add it.
#[doc(alias = "UnregisterSdkAbortObserver")]
pub fn unregister_sdk_abort_observer(observer: &'static AbortObserver) {
    let was_registered = SDK_OBSERVERS.unregister(observer);
    assert!(was_registered, "the observer is not registered");
}

/// Sets whether a panic prints its message and the return addresses. Builds without logs never do.
#[doc(alias = "EnableDefaultAbortObserver")]
pub fn enable_default_abort_observer(is_enabled: bool) {
    *DEFAULT.lock() = is_enabled;
}

/// Calls the observers. `print` is the one at the start. The panic handler does this.
#[doc(hidden)]
#[doc(alias("InvokeAbortObserver", "InvokeSdkAbortObserver"))]
pub fn notify_abort(info: &AbortInfo<'_>, print: fn(&AbortInfo<'_>)) {
    let is_enabled = *DEFAULT.lock();
    if crate::ENABLED && is_enabled {
        print(info);
    }
    for observers in [&OBSERVERS, &SDK_OBSERVERS] {
        observers.for_each(|observer| observer(info));
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::format;
    use std::string::String;
    use std::sync::Mutex;
    use std::vec::Vec;

    use super::*;

    #[test]
    fn observers_are_called_in_order() {
        static CALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());
        static FIRST: AbortObserver = Observer::new(|info| call("first", info));
        static SECOND: AbortObserver = Observer::new(|info| call("second", info));
        static LIBRARY: AbortObserver = Observer::new(|info| call("library", info));

        fn call(name: &str, info: &AbortInfo<'_>) {
            CALLS
                .lock()
                .unwrap()
                .push(format!("{name}: {}", info.message));
        }
        let notify = |number: u32| {
            let info = AbortInfo {
                message: format_args!("number {number}"),
                location: None,
                result: None,
            };
            notify_abort(&info, |info| call("default", info));
            core::mem::take(&mut *CALLS.lock().unwrap())
        };

        register_sdk_abort_observer(&LIBRARY);
        register_abort_observer(&FIRST);
        register_abort_observer(&SECOND);
        let all = ["default", "first", "second", "library"].map(|name| format!("{name}: number 1"));
        assert_eq!(notify(1), all[usize::from(!crate::ENABLED)..]);

        enable_default_abort_observer(false);
        unregister_abort_observer(&FIRST);
        unregister_sdk_abort_observer(&LIBRARY);
        assert_eq!(notify(2), ["second: number 2"]);
        unregister_abort_observer(&SECOND);
        enable_default_abort_observer(true);
    }
}
