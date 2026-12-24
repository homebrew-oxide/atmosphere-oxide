// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Which errors end the program.
//!
//! Functions with mounted file systems end the program when an error is not one that programs are
//! expected to handle. [`set_enabled_auto_abort`] turns that off, which most programs do first.

use alloc::vec::Vec;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use ams_os::thread::ThreadLocalSlot;
use ams_os::{Mutex, abort_with, expect_success};
use ams_results::{Error, Result, fs};

/// What to do with an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbortSpecifier {
    /// Ends the program if programs are not expected to handle the error.
    Default,
    Abort,
    Return,
}

/// Decides what to do with an error.
pub type ResultHandler = fn(Error) -> AbortSpecifier;

static IS_AUTO_ABORT_ENABLED: AtomicBool = AtomicBool::new(true);
static IS_HANDLED_BY_APPLICATION: AtomicBool = AtomicBool::new(false);
static DEFAULT_HANDLER: Mutex<ResultHandler> = Mutex::new(handle_by_default);

/// The handlers that threads have used. A thread remembers the index plus one.
static HANDLERS: Mutex<Vec<ResultHandler>> = Mutex::new(Vec::new());
static HANDLER_OF_THREAD: Mutex<Option<ThreadLocalSlot>> = Mutex::new(None);

#[doc(alias = "DefaultResultHandler")]
fn handle_by_default(_error: Error) -> AbortSpecifier {
    match IS_AUTO_ABORT_ENABLED.load(Relaxed) {
        true => AbortSpecifier::Default,
        false => AbortSpecifier::Return,
    }
}

fn with_handler_of_thread<T>(function: impl FnOnce(&ThreadLocalSlot) -> T) -> T {
    let mut slot = HANDLER_OF_THREAD.lock();
    function(slot.get_or_insert_with(|| expect_success(ThreadLocalSlot::new(None))))
}

fn index_of(handler: ResultHandler) -> usize {
    let mut handlers = HANDLERS.lock();
    let index = handlers
        .iter()
        .position(|&other| core::ptr::fn_addr_eq(other, handler));
    index.unwrap_or_else(|| {
        handlers.push(handler);
        handlers.len() - 1
    })
}

fn current_handler() -> ResultHandler {
    match with_handler_of_thread(ThreadLocalSlot::get) {
        0 => *DEFAULT_HANDLER.lock(),
        value => HANDLERS.lock()[value - 1],
    }
}

/// Sets whether errors that programs are not expected to handle end the program.
pub fn set_enabled_auto_abort(is_enabled: bool) {
    IS_AUTO_ABORT_ENABLED.store(is_enabled, Relaxed);
}

/// Sets what threads without an own handler do. `None` brings the first behavior back.
#[doc(alias = "SetDefaultFsContextResultHandler")]
pub fn set_default_result_handler(handler: Option<ResultHandler>) {
    *DEFAULT_HANDLER.lock() = handler.unwrap_or(handle_by_default);
}

/// Sets whether this program is an application, which is expected to handle fewer errors.
pub fn set_result_handled_by_application(is_application: bool) {
    IS_HANDLED_BY_APPLICATION.store(is_application, Relaxed);
}

/// Gives the current thread its own handler while this value lives.
#[doc(alias("ScopedFsContext", "SetCurrentThreadFsContext"))]
#[derive(Debug)]
pub struct ScopedResultHandler {
    previous: usize,
    /// Another thread has another handler.
    not_send: PhantomData<*const ()>,
}

impl ScopedResultHandler {
    pub fn new(handler: ResultHandler) -> Self {
        let value = index_of(handler) + 1;
        let previous = with_handler_of_thread(|slot| {
            let previous = slot.get();
            slot.set(value);
            previous
        });
        Self {
            previous,
            not_send: PhantomData,
        }
    }
}

impl Drop for ScopedResultHandler {
    fn drop(&mut self) {
        with_handler_of_thread(|slot| slot.set(self.previous));
    }
}

/// Lets functions return all errors to the current thread while this value lives.
#[derive(Debug)]
pub struct ScopedAutoAbortDisabler {
    _handler: ScopedResultHandler,
}

impl ScopedAutoAbortDisabler {
    pub fn new() -> Self {
        Self {
            _handler: ScopedResultHandler::new(|_| AbortSpecifier::Return),
        }
    }
}

impl Default for ScopedAutoAbortDisabler {
    fn default() -> Self {
        Self::new()
    }
}

/// Returns whether an error has to end the program.
pub fn is_abort_needed(error: Error) -> bool {
    match current_handler()(error) {
        AbortSpecifier::Default => {
            let is_handled = fs::HANDLED_BY_ALL_PROCESS.contains(error)
                || !IS_HANDLED_BY_APPLICATION.load(Relaxed)
                    && fs::HANDLED_BY_SYSTEM_PROCESS.contains(error);
            !is_handled
        }
        AbortSpecifier::Abort => true,
        AbortSpecifier::Return => false,
    }
}

/// Ends the program if the error is not one that it is expected to handle.
#[doc(alias = "AMS_FS_R_TRY")]
#[track_caller]
pub(crate) fn check<T>(result: Result<T>) -> Result<T> {
    if let Err(error) = result
        && is_abort_needed(error)
    {
        abort_with(error);
    }
    result
}
