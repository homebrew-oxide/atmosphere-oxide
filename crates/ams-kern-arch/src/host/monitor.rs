// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A secure monitor that tests can replace.

use std::sync::Mutex;

type Handler = fn(u16, &mut [u64; 8]);

static HANDLER: Mutex<Option<Handler>> = Mutex::new(None);

/// Sets the function that answers all calls. It gets the number of the caller and
/// the registers.
pub fn set_handler(handler: Handler) {
    *HANDLER.lock().unwrap() = Some(handler);
}

/// Calls the function of [`set_handler`].
///
/// # Panics
///
/// Panics if there is none.
///
/// # Safety
///
/// This is always safe here.
pub unsafe fn call<const ID: u16>(registers: &mut [u64; 8]) {
    let handler = *HANDLER.lock().unwrap();
    handler.expect("the test has no secure monitor")(ID, registers);
}
