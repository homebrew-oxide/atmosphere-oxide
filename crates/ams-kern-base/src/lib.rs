// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What every part of the kernel builds on: the current thread, locks, the
//! switch between threads, and memory for objects.
//!
//! # Threads and processes
//!
//! A thread has up to three parts.
//!
//! - [`thread::ThreadControl`] is what a core needs to run it. These are in a
//!   table that is never freed, and only have atomic fields. That is why
//!   [`thread::current`] is safe and returns a `&'static` reference.
//! - The entry in the [`Scheduler`](ams_kern_core::scheduler::Scheduler) has
//!   everything that decides whether it runs. It has the same index.
//! - The object that processes have handles for is defined elsewhere, in a
//!   [`slab::Slab`].
//!
//! [`process::ProcessControl`] is the same for a process.
//!
//! # Objects
//!
//! Objects are in slabs of a fixed size and never move. A [`slab::KRef`] is a
//! counted reference. Dropping the last one does not destroy the object, because
//! that can block. It only puts the object on a list of the current thread, and
//! [`slab::destroy_closed`] works on that list later, when no lock is held. So a
//! reference can be dropped anywhere, except on the idle threads.
//!
//! A thread can be in several queues at once, but no queue points to it. The
//! queues are in the scheduler and name threads by index and generation.
//!
//! # Locks
//!
//! State is inside the lock that protects it, so there is no way to reach it
//! without the guard. Take locks in this order:
//!
//! 1. [`mutex::LightMutex`]. The thread sleeps while it waits, and lends its
//!    priority to the owner. The types that have one document the order among
//!    them.
//! 2. The scheduler lock, [`sched::lock`]. It is not recursive. Values outside of
//!    the scheduler that it protects are in a [`cell::SchedulerCell`].
//! 3. [`mutex::SpinMutex`] and [`mutex::InterruptMutex`]. Nothing else is locked
//!    while one of them is held.
//!
//! The second and third kind keep the thread on its core, see
//! [`sched::DispatchGuard`]. A thread must not sleep then. Interrupt handlers can
//! only use [`mutex::InterruptMutex`].
//!
//! # Tests
//!
//! On the host, `simulation::Simulation` runs threads of the kernel one at a
//! time and in a fixed order, with a clock that only moves on request.

#![cfg_attr(any(target_os = "none", target_os = "horizon"), no_std)]
#![deny(unsafe_code)]

#[allow(unsafe_code)]
pub mod cache;
#[allow(unsafe_code)]
pub mod cell;
pub mod interrupt;
#[allow(unsafe_code)]
pub mod mutex;
pub mod process;
pub mod resource_limit;
#[allow(unsafe_code)]
pub mod sched;
#[allow(unsafe_code)]
pub mod secure_monitor;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
#[allow(unsafe_code)]
pub mod simulation;
#[allow(unsafe_code)]
pub mod slab;
#[cfg(test)]
mod tests;
#[allow(unsafe_code)]
pub mod thread;
