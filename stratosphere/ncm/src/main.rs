// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
extern crate alloc;

#[cfg(target_os = "horizon")]
mod heap;
#[cfg(target_os = "horizon")]
mod horizon;

#[cfg(not(target_os = "horizon"))]
fn main() {}
