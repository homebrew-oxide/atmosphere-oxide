// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

use ams_results::{Result, os};

use crate::sync::Mutex;

const SLOT_COUNT: usize = 32;
/// How often destructors run again because one of them has set a value.
#[doc(alias = "TryCallDestructorCount")]
const DESTRUCTOR_ROUNDS: usize = 4;

#[derive(Clone, Copy)]
struct Slot {
    is_used: bool,
    /// Changes for every owner, so that values of the last one do not count.
    generation: u32,
    destructor: Option<fn(usize)>,
}

#[doc(alias = "TlsManager")]
static SLOTS: Mutex<[Slot; SLOT_COUNT]> = Mutex::new(
    [Slot {
        is_used: false,
        generation: 0,
        destructor: None,
    }; SLOT_COUNT],
);

/// The values of one thread. Only that thread uses them.
pub(super) struct LocalValues {
    values: [AtomicUsize; SLOT_COUNT],
    /// The generations of the slots when the values were set.
    generations: [AtomicU32; SLOT_COUNT],
}

impl LocalValues {
    pub const fn new() -> Self {
        Self {
            values: [const { AtomicUsize::new(0) }; SLOT_COUNT],
            generations: [const { AtomicU32::new(0) }; SLOT_COUNT],
        }
    }

    /// Calls the destructors of all values and clears them.
    #[doc(alias = "InvokeTlsDestructors")]
    pub fn destroy(&self) {
        for _ in 0..=DESTRUCTOR_ROUNDS {
            let mut is_clear = true;
            for (index, value) in self.values.iter().enumerate() {
                let value = value.swap(0, Relaxed);
                let generation = self.generations[index].load(Relaxed);
                let slot = SLOTS.lock()[index];
                if value == 0 || !slot.is_used || slot.generation != generation {
                    continue;
                }
                is_clear = false;
                if let Some(destructor) = slot.destructor {
                    destructor(value);
                }
            }
            if is_clear {
                break;
            }
        }
    }
}

/// A value that every thread has for itself. It is zero until the thread sets it.
///
/// There are 32 slots for the whole program.
#[doc(alias = "TlsSlot")]
#[doc(alias = "SdkAllocateTlsSlot")]
pub struct ThreadLocalSlot {
    index: usize,
    generation: u32,
}

impl ThreadLocalSlot {
    /// Reserves a slot. When a thread ends with a value that is not zero, it calls `destructor` with
    /// the value.
    ///
    /// # Errors
    ///
    /// [`OUT_OF_RESOURCE`](os::OUT_OF_RESOURCE) if all slots are in use.
    #[doc(alias = "AllocateTlsSlot")]
    pub fn new(destructor: Option<fn(usize)>) -> Result<Self> {
        let mut slots = SLOTS.lock();
        let index = slots.iter().position(|slot| !slot.is_used);
        let index = index.ok_or(os::OUT_OF_RESOURCE)?;
        let slot = &mut slots[index];
        slot.is_used = true;
        slot.generation = slot.generation.wrapping_add(1);
        slot.destructor = destructor;
        Ok(Self {
            index,
            generation: slot.generation,
        })
    }

    #[doc(alias = "GetTlsValue")]
    pub fn get(&self) -> usize {
        let local = &super::current().local;
        match local.generations[self.index].load(Relaxed) == self.generation {
            true => local.values[self.index].load(Relaxed),
            false => 0,
        }
    }

    #[doc(alias = "SetTlsValue")]
    pub fn set(&self, value: usize) {
        let local = &super::current().local;
        local.generations[self.index].store(self.generation, Relaxed);
        local.values[self.index].store(value, Relaxed);
    }
}

/// Frees the slot without calling the destructor.
impl Drop for ThreadLocalSlot {
    #[doc(alias = "FreeTlsSlot")]
    fn drop(&mut self) {
        SLOTS.lock()[self.index].is_used = false;
    }
}

impl fmt::Debug for ThreadLocalSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThreadLocalSlot")
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}
