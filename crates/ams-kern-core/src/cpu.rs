// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Cores, sets of cores and thread priorities.

use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::{AcqRel, Acquire};
use core::{fmt, hint};

use ams_svc::{HIGHEST_THREAD_PRIORITY, LOWEST_THREAD_PRIORITY, SYSTEM_THREAD_PRIORITY_HIGHEST};

/// The number of physical cores.
#[doc(alias = "NumCores")]
pub const NUM_CORES: usize = 4;

/// The number of cores that a process can name.
#[doc(alias = "NumVirtualCores")]
pub const NUM_VIRTUAL_CORES: usize = 64;

/// The number of priorities that threads other than the idle ones can have.
pub const NUM_PRIORITIES: usize = (LOWEST_THREAD_PRIORITY - HIGHEST_THREAD_PRIORITY + 1) as usize;

/// A physical core.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CoreId(u8);

impl CoreId {
    pub const FIRST: Self = Self(0);
    pub const LAST: Self = Self(NUM_CORES as u8 - 1);

    pub const fn new(index: usize) -> Option<Self> {
        if index < NUM_CORES {
            Some(Self(index as u8))
        } else {
            None
        }
    }

    /// Returns the physical core behind a virtual one.
    ///
    /// Every virtual core exists, but only the last one and the first four have
    /// a physical core of their own.
    #[doc(alias = "VirtualToPhysicalCoreMap")]
    pub const fn from_virtual(core: usize) -> Option<Self> {
        match core {
            0..NUM_CORES => Some(Self(core as u8)),
            63 => Some(Self::LAST),
            NUM_CORES..63 => Some(Self::FIRST),
            _ => None,
        }
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }

    pub fn all() -> impl DoubleEndedIterator<Item = Self> + ExactSizeIterator {
        (0..NUM_CORES as u8).map(Self)
    }
}

impl fmt::Debug for CoreId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "core {}", self.0)
    }
}

/// A set of physical cores.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
#[doc(alias = "KAffinityMask")]
pub struct CoreMask(u8);

impl CoreMask {
    pub const EMPTY: Self = Self(0);
    pub const ALL: Self = Self((1 << NUM_CORES) - 1);

    pub const fn only(core: CoreId) -> Self {
        Self(1 << core.0)
    }

    pub const fn from_bits_truncate(bits: u64) -> Self {
        Self(bits as u8 & Self::ALL.0)
    }

    /// Returns the physical cores behind a set of virtual ones.
    #[doc(alias = "ConvertVirtualCoreMaskToPhysical")]
    pub fn from_virtual(virtual_mask: u64) -> Self {
        (0..NUM_VIRTUAL_CORES)
            .filter(|core| virtual_mask & 1 << core != 0)
            .filter_map(CoreId::from_virtual)
            .collect()
    }

    pub const fn bits(self) -> u64 {
        self.0 as u64
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[doc(alias = "GetAffinity")]
    pub const fn contains(self, core: CoreId) -> bool {
        self.0 & 1 << core.0 != 0
    }

    pub const fn insert(&mut self, core: CoreId) {
        self.0 |= 1 << core.0;
    }

    pub const fn remove(&mut self, core: CoreId) {
        self.0 &= !(1 << core.0);
    }

    pub const fn without(self, core: CoreId) -> Self {
        Self(self.0 & !(1 << core.0))
    }

    /// Returns the core with the highest number.
    pub const fn last(self) -> Option<CoreId> {
        match self.0.checked_ilog2() {
            Some(core) => Some(CoreId(core as u8)),
            None => None,
        }
    }

    pub fn iter(self) -> impl Iterator<Item = CoreId> {
        CoreId::all().filter(move |&core| self.contains(core))
    }
}

impl FromIterator<CoreId> for CoreMask {
    fn from_iter<I: IntoIterator<Item = CoreId>>(cores: I) -> Self {
        let mut mask = Self::EMPTY;
        cores.into_iter().for_each(|core| mask.insert(core));
        mask
    }
}

impl fmt::Debug for CoreMask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CoreMask({:#06b})", self.0)
    }
}

/// A place where cores wait until all of them are there. After that they can see
/// what the others wrote before.
#[doc(alias = "SynchronizeAllCores")]
#[derive(Debug, Default)]
pub struct CoreBarrier {
    arrivals: AtomicU32,
}

impl CoreBarrier {
    pub const fn new() -> Self {
        Self {
            arrivals: AtomicU32::new(0),
        }
    }

    /// Waits until `count` cores have called this. The number must be the same for
    /// all calls, and a power of two.
    pub fn wait(&self, count: u32) {
        let round = self.arrivals.fetch_add(1, AcqRel) / count;
        while self.arrivals.load(Acquire) / count == round {
            hint::spin_loop();
        }
    }
}

/// The priority of a thread. Lower numbers run first, so the order of this type
/// is from the most to the least important.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Priority(u8);

impl Priority {
    pub const HIGHEST: Self = Self(HIGHEST_THREAD_PRIORITY as u8);
    pub const LOWEST: Self = Self(LOWEST_THREAD_PRIORITY as u8);

    /// The priority of the threads that initialize each core.
    #[doc(alias = "MainThreadPriority")]
    pub const MAIN: Self = Self(1);

    /// A priority below all others. Threads with it are in no queue and only
    /// run if a core has nothing else to do.
    #[doc(alias = "IdleThreadPriority")]
    pub const IDLE: Self = Self(Self::LOWEST.0 + 1);

    /// The lowest priority of a thread that has to terminate.
    #[doc(alias = "TerminatingThreadPriority")]
    pub const TERMINATING: Self = Self(SYSTEM_THREAD_PRIORITY_HIGHEST as u8 - 1);

    /// Threads below this stay on their core if they would move only to help an
    /// idle one.
    #[doc(alias = "HighestCoreMigrationAllowedPriority")]
    pub const HIGHEST_WITH_MIGRATION: Self = Self(2);

    /// Returns the priority for a number from a process.
    pub const fn new(value: i32) -> Option<Self> {
        if HIGHEST_THREAD_PRIORITY <= value && value <= LOWEST_THREAD_PRIORITY {
            Some(Self(value as u8))
        } else {
            None
        }
    }

    pub const fn value(self) -> i32 {
        self.0 as i32
    }

    pub(crate) const fn index(self) -> usize {
        self.0 as usize
    }

    pub(crate) const fn from_index(index: u32) -> Self {
        Self(index as u8)
    }

    /// Returns the next more important priority.
    #[must_use]
    pub const fn raised(self) -> Self {
        Self(self.0.saturating_sub(1))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering::Relaxed;

    use super::*;

    #[test]
    fn virtual_cores_map_to_physical_ones() {
        let map = |core| CoreId::from_virtual(core).map(CoreId::index);
        assert_eq!(
            [0, 1, 2, 3, 4, 62, 63].map(map),
            [0, 1, 2, 3, 0, 0, 3].map(Some)
        );
        assert_eq!(map(64), None);
        assert_eq!(CoreMask::from_virtual(1 << 63 | 1 << 40).bits(), 0b1001);
        assert_eq!(CoreMask::from_virtual(u64::MAX), CoreMask::ALL);
    }

    #[test]
    fn core_masks_are_sets() {
        let mut mask = CoreMask::from_bits_truncate(0xF6);
        assert_eq!(mask.bits(), 0b0110);
        assert_eq!(mask.last(), CoreId::new(2));
        mask.remove(CoreId(2));
        assert_eq!(mask, CoreMask::only(CoreId(1)));
        assert_eq!(CoreMask::EMPTY.last(), None);
    }

    #[test]
    fn cores_wait_for_each_other() {
        const ROUNDS: usize = 200;
        let barrier = CoreBarrier::new();
        let arrived = [const { AtomicU32::new(0) }; ROUNDS];
        std::thread::scope(|scope| {
            for _ in CoreId::all() {
                scope.spawn(|| {
                    for arrived in &arrived {
                        arrived.fetch_add(1, Relaxed);
                        barrier.wait(NUM_CORES as u32);
                        assert_eq!(arrived.load(Relaxed), NUM_CORES as u32);
                    }
                });
            }
        });
    }

    #[test]
    fn priorities_are_checked() {
        assert_eq!(Priority::new(-1), None);
        assert_eq!(Priority::new(64), None);
        assert_eq!(Priority::new(63), Some(Priority::LOWEST));
        assert!(Priority::IDLE > Priority::LOWEST);
        assert_eq!(Priority::HIGHEST.raised(), Priority::HIGHEST);
        assert_eq!(Priority::TERMINATING.value(), 15);
    }
}
