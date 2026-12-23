// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Locks and what threads wait on for each other.
//!
//! Everything here has a `const` constructor, works in a `static` and never allocates.

mod barrier;
mod busy_mutex;
mod critical_section;
mod light_event;
mod mutex;
mod preemption;
mod recursive_mutex;
mod rw_busy_mutex;
mod rw_lock;
mod semaphore;

pub use barrier::Barrier;
pub use busy_mutex::{BusyMutex, BusyMutexGuard};
pub use critical_section::{Condition, CriticalSection};
pub use light_event::LightEvent;
pub use mutex::{ConditionVariable, Mutex, MutexGuard, WaitStatus};
pub use recursive_mutex::{RecursiveMutex, RecursiveMutexGuard};
pub use rw_busy_mutex::{RwBusyMutex, RwBusyMutexReadGuard, RwBusyMutexWriteGuard};
pub use rw_lock::{RwLock, RwLockReadGuard, RwLockWriteGuard};
pub use semaphore::{LightSemaphore, Semaphore};
