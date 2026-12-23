// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The supervisor calls of the kernel.
//!
//! This is where the kernel meets code that it does not trust. Each function in
//! [`calls`] gets what a process has put into its registers, checks it, and then
//! uses the objects of [`ams_kern`]. [`CALLS`] connects the functions to the
//! numbers of the calls.
//!
//! # Rules for a call
//!
//! - The checks have a fixed order, because a process can see which one failed.
//! - Memory of the process is read and written once. What was checked is a copy.
//! - A range is checked for its alignment, for an overflow and for its region
//!   before anything uses it.
//! - Values from the process can have bits and numbers without a meaning.

#![cfg_attr(any(target_os = "none", target_os = "horizon"), no_std)]
#![deny(unsafe_code)]

pub mod calls;
mod table;
#[cfg(test)]
mod tests;
mod time;

pub use table::CALLS;
