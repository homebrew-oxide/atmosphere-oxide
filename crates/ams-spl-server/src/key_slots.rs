// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Which keys are in the slots of the security engine.
//!
//! The clients get virtual slots, of which there are more than physical ones. A key goes into a
//! physical slot when somebody needs it, and replaces the one that nobody has used for the longest
//! time.

use ams_results::{Result, spl};
use ams_spl::{AccessKey, KeySource};

const PHYSICAL_COUNT: usize = 6;
const VIRTUAL_COUNT: usize = 9;
/// The number of the first virtual slot.
#[doc(alias = "AesKeySlotMin")]
const VIRTUAL_START: i32 = 16;

/// Who may use a virtual slot. The server itself is 0.
pub type Owner = usize;

/// How to load a key again.
#[derive(Clone, Copy)]
#[doc(alias = "AesKeySlotContents")]
pub enum Contents {
    Empty,
    Key(AccessKey, KeySource),
    Prepared(AccessKey),
}

/// A slot that exists and belongs to the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// Only 1.0.0 has these for clients. They belong to everybody.
    Physical(u8),
    Virtual(u8),
}

#[derive(Clone, Copy)]
struct VirtualSlot {
    owner: Option<Owner>,
    contents: Contents,
}

#[derive(Clone, Copy)]
#[doc(alias = "AesKeySlotCacheEntry")]
struct CacheEntry {
    physical: u8,
    /// The slot whose key is there.
    user: Option<Slot>,
}

#[doc(alias = "AesKeySlotCache")]
pub struct KeySlots {
    /// The slots of the security engine, with the last used one first.
    cache: [CacheEntry; PHYSICAL_COUNT],
    physical: [Contents; PHYSICAL_COUNT],
    virtual_slots: [VirtualSlot; VIRTUAL_COUNT],
    allows_physical: bool,
}

impl KeySlots {
    pub const fn new() -> Self {
        let mut cache = [CacheEntry {
            physical: 0,
            user: None,
        }; PHYSICAL_COUNT];
        let mut index = 0;
        while index < PHYSICAL_COUNT {
            cache[index].physical = (PHYSICAL_COUNT - 1 - index) as u8;
            index += 1;
        }
        Self {
            cache,
            physical: [Contents::Empty; PHYSICAL_COUNT],
            virtual_slots: [VirtualSlot {
                owner: None,
                contents: Contents::Empty,
            }; VIRTUAL_COUNT],
            allows_physical: false,
        }
    }

    /// Lets clients use the numbers of physical slots.
    pub fn allow_physical(&mut self) {
        self.allows_physical = true;
    }

    /// Takes a free virtual slot and returns its number.
    #[doc(alias = "AllocateAesKeySlot")]
    pub fn allocate(&mut self, owner: Owner) -> Result<i32> {
        let mut slots = self.virtual_slots.iter_mut();
        let index = slots.position(|slot| slot.owner.is_none());
        let index = index.ok_or(spl::NO_AVAILABLE_KEY_SLOT)?;
        self.virtual_slots[index] = VirtualSlot {
            owner: Some(owner),
            contents: Contents::Empty,
        };
        Ok(VIRTUAL_START + index as i32)
    }

    /// Finds the slot with a number from a client.
    #[doc(alias = "TestAesKeySlot")]
    pub fn check(&self, number: i32, owner: Owner) -> Result<Slot> {
        if self.allows_physical && (0..PHYSICAL_COUNT as i32).contains(&number) {
            return Ok(Slot::Physical(number as u8));
        }
        let index = number.wrapping_sub(VIRTUAL_START) as usize;
        match self.virtual_slots.get(index) {
            Some(slot) if slot.owner == Some(owner) => Ok(Slot::Virtual(index as u8)),
            _ => Err(spl::INVALID_KEY_SLOT),
        }
    }

    /// Returns the virtual slots of an owner.
    pub fn owned_by(&self, owner: Owner) -> impl Iterator<Item = Slot> + use<> {
        let is_owned = self.virtual_slots.map(|slot| slot.owner == Some(owner));
        (0..VIRTUAL_COUNT as u8)
            .filter(move |&index| is_owned[usize::from(index)])
            .map(Slot::Virtual)
    }

    /// Finds the physical slot for a key, and what to load into it if the key is not there.
    #[doc(alias = "GetPhysicalAesKeySlot")]
    pub fn activate(&mut self, slot: Slot) -> (u32, Option<Contents>) {
        let is_target = |entry: &CacheEntry| match slot {
            Slot::Physical(physical) => entry.physical == physical,
            Slot::Virtual(_) => entry.user == Some(slot),
        };
        let index = self.cache.iter().position(is_target);
        let index = index.unwrap_or(PHYSICAL_COUNT - 1);
        self.cache[..=index].rotate_right(1);

        let entry = &mut self.cache[0];
        let is_loaded = entry.user == Some(slot);
        entry.user = Some(slot);
        let contents = (!is_loaded).then(|| *self.contents(slot));
        (self.cache[0].physical.into(), contents)
    }

    /// Forgets the last user of a physical slot, because its key did not get there.
    pub fn deactivate(&mut self) {
        self.cache[0].user = None;
    }

    /// Remembers which key the user of a slot has loaded.
    pub fn set_contents(&mut self, slot: Slot, contents: Contents) {
        *self.contents(slot) = contents;
    }

    fn contents(&mut self, slot: Slot) -> &mut Contents {
        match slot {
            Slot::Physical(index) => &mut self.physical[usize::from(index)],
            Slot::Virtual(index) => &mut self.virtual_slots[usize::from(index)].contents,
        }
    }

    /// Frees a virtual slot. Returns the physical slot that still has the key, if there is one.
    #[doc(alias = "DeallocateAesKeySlot")]
    pub fn free(&mut self, slot: Slot) -> Result<Option<u32>> {
        let Slot::Virtual(index) = slot else {
            return Err(spl::INVALID_KEY_SLOT);
        };
        self.virtual_slots[usize::from(index)] = VirtualSlot {
            owner: None,
            contents: Contents::Empty,
        };
        let cached = self.cache.iter().position(|entry| entry.user == Some(slot));
        Ok(cached.map(|index| {
            self.cache[index].user = None;
            self.cache[index..].rotate_left(1);
            self.cache[PHYSICAL_COUNT - 1].physical.into()
        }))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec::Vec;

    use super::*;

    const KEY: Contents = Contents::Prepared(AccessKey([1; 16]));

    fn slot(slots: &KeySlots, number: i32) -> Slot {
        slots.check(number, 1).unwrap()
    }

    #[test]
    fn gives_out_each_slot_once() {
        let mut slots = KeySlots::new();
        for number in 16..25 {
            assert_eq!(slots.allocate(1), Ok(number));
        }
        assert_eq!(slots.allocate(1), Err(spl::NO_AVAILABLE_KEY_SLOT));
        let freed = slot(&slots, 20);
        assert_eq!(slots.free(freed), Ok(None));
        assert_eq!(slots.check(20, 1), Err(spl::INVALID_KEY_SLOT));
        assert_eq!(slots.allocate(2), Ok(20));
        assert_eq!(slots.check(20, 1), Err(spl::INVALID_KEY_SLOT));
        assert_eq!(slots.check(20, 2), Ok(Slot::Virtual(4)));
        assert_eq!(slots.owned_by(1).count(), 8);
        for number in [i32::MIN, -1, 0, 5, 15, 25, i32::MAX] {
            assert_eq!(slots.check(number, 1), Err(spl::INVALID_KEY_SLOT));
        }
    }

    #[test]
    fn replaces_the_key_that_was_not_used_for_longest() {
        let mut slots = KeySlots::new();
        let used: Vec<_> = (0..8)
            .map(|_| {
                let number = slots.allocate(1).unwrap();
                let slot = slot(&slots, number);
                slots.set_contents(slot, KEY);
                slot
            })
            .collect();
        for (physical, &slot) in used[..6].iter().enumerate() {
            let (active, contents) = slots.activate(slot);
            assert_eq!(active, physical as u32);
            assert!(matches!(contents, Some(Contents::Prepared(_))));
        }
        // Slot 0 is used again, so slot 1 is the oldest one.
        assert!(matches!(slots.activate(used[0]), (0, None)));
        assert!(matches!(slots.activate(used[6]), (1, Some(_))));
        assert!(matches!(slots.activate(used[1]), (2, Some(_))));

        // A free physical slot is the next to be used, no matter how old the others are.
        assert_eq!(slots.free(used[0]), Ok(Some(0)));
        assert!(matches!(slots.activate(used[7]), (0, Some(_))));
        assert!(matches!(slots.activate(used[2]), (3, Some(_))));
    }

    #[test]
    fn has_physical_slots_for_the_first_version() {
        let mut slots = KeySlots::new();
        slots.allow_physical();
        let physical = slots.check(2, 1).unwrap();
        assert_eq!(physical, Slot::Physical(2));
        slots.set_contents(physical, KEY);
        assert!(matches!(slots.activate(physical), (2, Some(_))));
        assert!(matches!(slots.activate(physical), (2, None)));
        assert_eq!(slots.free(physical), Err(spl::INVALID_KEY_SLOT));
        assert_eq!(slots.check(-1, 1), Err(spl::INVALID_KEY_SLOT));
        assert_eq!(slots.check(6, 1), Err(spl::INVALID_KEY_SLOT));

        // Virtual slots take the place of the key, which then has to be loaded again.
        for _ in 0..6 {
            let number = slots.allocate(1).unwrap();
            let slot = slot(&slots, number);
            slots.activate(slot);
        }
        assert!(matches!(
            slots.activate(physical),
            (2, Some(Contents::Prepared(_)))
        ));
    }
}
