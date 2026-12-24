// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What several tests need.

#![allow(dead_code, unused_imports)]

#[path = "../../../ams-fssrv-adapters/tests/common/mod.rs"]
mod server;

use std::panic::{AssertUnwindSafe, catch_unwind};

use ams_results::Error;

pub use server::*;

/// Checks that the function ends the program because of the error.
#[track_caller]
pub fn assert_aborts<T>(error: impl Into<Error>, function: impl FnOnce() -> T) {
    let Err(payload) = catch_unwind(AssertUnwindSafe(function)) else {
        panic!("the program goes on");
    };
    let message = payload.downcast::<String>().unwrap();
    assert_eq!(*message, format!("unexpected error {}", error.into()));
}
