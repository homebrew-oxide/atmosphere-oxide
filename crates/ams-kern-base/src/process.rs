// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The running process and the part of processes that is needed to run them.

use core::sync::atomic::Ordering::Relaxed;
use core::sync::atomic::{AtomicI64, AtomicU32, AtomicU64};

use ams_kern_arch::SetOnce;
use ams_kern_core::scheduler::{ProcessKey, ProcessStatus};

use crate::thread;

/// What a core needs of a process in order to run its threads.
#[derive(Debug)]
pub struct ProcessControl {
    status: ProcessStatus,
    key: AtomicU32,
    id: AtomicU64,
    translation: Translation,
    pub(crate) cpu_time: AtomicI64,
}

/// The value of `ttbr0_el1` for an address space: the address of the first page
/// table and the address space identifier.
#[derive(Debug)]
pub struct Translation(AtomicU64);

/// The address space of threads without a process.
#[doc(alias = "ActivateKernel")]
pub static KERNEL_TRANSLATION: Translation = Translation::new();

static PROCESSES: SetOnce<&'static [ProcessControl]> = SetOnce::new();

/// Provides the memory for all processes.
pub fn set_table(processes: &'static [ProcessControl]) {
    PROCESSES.set(processes);
}

/// Returns the process with an index in the scheduler.
///
/// # Panics
///
/// Panics if the table is smaller.
pub fn at(index: usize) -> &'static ProcessControl {
    &PROCESSES.get().expect("there is no table of processes")[index]
}

/// Returns the process of the current thread, if it has one.
#[doc(alias = "GetCurrentProcess")]
pub fn current() -> Option<&'static ProcessControl> {
    thread::current().process()
}

impl Translation {
    const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    pub(crate) fn get(&self) -> u64 {
        self.0.load(Relaxed)
    }

    /// Sets the value that cores load when they switch to the address space.
    /// Cores that already use it keep the old value.
    ///
    /// # Safety
    ///
    /// The value must fulfil what [`ams_kern_arch::cpu::switch_address_space`]
    /// expects, until it is replaced and no core uses it anymore.
    #[allow(unsafe_code)]
    pub unsafe fn set(&self, ttbr: u64) {
        self.0.store(ttbr, Relaxed);
    }
}

impl ProcessControl {
    pub const fn new() -> Self {
        Self {
            status: ProcessStatus::new(),
            key: AtomicU32::new(0),
            id: AtomicU64::new(0),
            translation: Translation::new(),
            cpu_time: AtomicI64::new(0),
        }
    }

    /// Prepares this for a new process, which has no address space yet.
    pub fn initialize(&self, key: ProcessKey, id: u64) {
        self.key.store(key.to_raw(), Relaxed);
        self.id.store(id, Relaxed);
        self.cpu_time.store(0, Relaxed);
    }

    pub fn status(&self) -> &ProcessStatus {
        &self.status
    }

    /// Returns the name of the process in the scheduler.
    ///
    /// # Panics
    ///
    /// Panics if there never was a process here.
    pub fn key(&self) -> ProcessKey {
        ProcessKey::from_raw(self.key.load(Relaxed)).expect("the process has no key")
    }

    #[doc(alias = "GetProcessId")]
    pub fn id(&self) -> u64 {
        self.id.load(Relaxed)
    }

    pub fn translation(&self) -> &Translation {
        &self.translation
    }

    /// Returns the ticks for which threads of the process have run, up to the
    /// last switch.
    pub fn cpu_time(&self) -> i64 {
        self.cpu_time.load(Relaxed)
    }
}

impl Default for ProcessControl {
    fn default() -> Self {
        Self::new()
    }
}
