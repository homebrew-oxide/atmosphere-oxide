// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! `fs` has the services for file systems.
//!
//! Like the original, it is not finished: it registers the services, but no thread serves their
//! clients. A release does not contain it.

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
extern crate alloc;

#[cfg(target_os = "horizon")]
mod horizon;

#[cfg(target_os = "horizon")]
mod keys {
    include!(concat!(env!("OUT_DIR"), "/keys.rs"));
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
