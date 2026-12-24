// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Threads, processes and the other objects that processes have handles for.
//!
//! An object has parts in up to three places, see [`ams_kern_base`]. The types
//! here own the rest. They hold what an object needs until its end, and give it
//! back in the right order.
//!
//! # References
//!
//! - A handle, a wait and a thread that uses an object keep it with a
//!   [`KRef`](ams_kern_base::slab::KRef).
//! - A thread keeps its process, but a process only has a list with the names of
//!   its threads.
//! - Threads and processes keep themselves while they run. A thread that ends
//!   gives that reference to [`worker`], because it still needs its own stack.

#![cfg_attr(any(target_os = "none", target_os = "horizon"), no_std)]
#![deny(unsafe_code)]

pub mod address;
#[allow(unsafe_code)]
pub mod current;
#[allow(unsafe_code)]
pub mod debug;
pub mod device_space;
pub mod dump;
pub mod ends;
pub mod event;
#[allow(unsafe_code)]
pub mod exception;
pub mod interrupt_event;
pub mod io;
pub mod kernel;
pub mod lent_memory;
pub mod light_session;
#[allow(unsafe_code)]
pub mod log;
pub mod memory;
pub mod names;
pub mod object;
mod pool;
pub mod port;
pub mod process;
pub mod session;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub mod simulation;
pub mod slabs;
#[allow(unsafe_code)]
pub mod sleep;
#[allow(unsafe_code)]
pub mod smmu;
#[cfg(any(test, target_os = "none", target_os = "horizon"))]
#[allow(unsafe_code)]
pub mod stop;
pub mod sync;
#[allow(unsafe_code)]
pub mod system_control;
#[cfg(test)]
mod tests;
#[allow(unsafe_code)]
pub mod thread;
pub mod worker;
