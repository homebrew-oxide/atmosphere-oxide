// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The numbers that a process uses for objects of the kernel.

use core::fmt;

use ams_results::{Result, svc};
use ams_svc::Handle;

const INDEX_BITS: u32 = 15;
const INDEX_MASK: u32 = (1 << INDEX_BITS) - 1;
const LINEAR_ID_MASK: u32 = (1 << 15) - 1;
const MIN_LINEAR_ID: u16 = 1;
const MAX_LINEAR_ID: u16 = LINEAR_ID_MASK as u16;

/// The handles of a process.
///
/// A handle is the index of a slot with a number that changes on every use, so
/// a handle that was closed usually does not match the next object in the slot.
/// The values are the ones that official kernels give out.
#[doc(alias = "KHandleTable")]
pub struct HandleTable<O> {
    slots: [Slot<O>; HandleTable::<()>::MAX_SIZE],
    first_free: Option<u16>,
    size: u16,
    count: u16,
    max_count: u16,
    next_linear_id: u16,
}

struct Slot<O> {
    state: SlotState,
    object: Option<O>,
}

#[derive(Clone, Copy)]
enum SlotState {
    Free { next: Option<u16> },
    Used { linear_id: u16 },
}

/// A handle without an object, which only the kernel knows.
///
/// Give it to [`HandleTable::register`] or [`HandleTable::unreserve`] of the
/// same table. Otherwise the slot stays in use until the process ends.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "the slot stays in use"]
pub struct Reservation {
    index: u16,
    linear_id: u16,
}

impl Reservation {
    pub const fn handle(&self) -> Handle {
        encode(self.index, self.linear_id)
    }
}

const fn encode(index: u16, linear_id: u16) -> Handle {
    Handle(index as u32 | (linear_id as u32) << INDEX_BITS)
}

impl HandleTable<()> {
    #[doc(alias = "MaxTableSize")]
    pub const MAX_SIZE: usize = 1024;
}

impl<O> HandleTable<O> {
    /// Creates a table without space. It is large, so it should be created where
    /// it stays, and then get its size with [`initialize`](Self::initialize).
    pub const fn new() -> Self {
        Self {
            slots: [const {
                Slot {
                    state: SlotState::Free { next: None },
                    object: None,
                }
            }; HandleTable::<()>::MAX_SIZE],
            first_free: None,
            size: 0,
            count: 0,
            max_count: 0,
            next_linear_id: MIN_LINEAR_ID,
        }
    }

    /// Prepares an empty table for `size` handles, or as many as possible if
    /// `size` is not positive.
    pub fn initialize(&mut self, size: i32) -> Result {
        let size = match usize::try_from(size) {
            Ok(0) | Err(_) => self.slots.len(),
            Ok(size) if size <= self.slots.len() => size,
            Ok(_) => return Err(svc::OUT_OF_MEMORY),
        };
        self.size = size as u16;
        self.count = 0;
        self.max_count = 0;
        self.next_linear_id = MIN_LINEAR_ID;
        self.first_free = None;
        for (index, slot) in (0..self.size).zip(&mut self.slots) {
            slot.object = None;
            slot.state = SlotState::Free {
                next: self.first_free,
            };
            self.first_free = Some(index);
        }
        Ok(())
    }

    #[doc(alias = "GetTableSize")]
    pub const fn size(&self) -> usize {
        self.size as usize
    }

    #[doc(alias = "GetCount")]
    pub const fn len(&self) -> usize {
        self.count as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    #[doc(alias = "GetMaxCount")]
    pub const fn max_len(&self) -> usize {
        self.max_count as usize
    }

    /// Makes every handle invalid. The objects stay in the table until
    /// [`take_closed`](Self::take_closed) has returned them.
    #[doc(alias = "Finalize")]
    pub fn close(&mut self) {
        self.size = 0;
        self.count = 0;
        self.first_free = None;
    }

    /// Returns the next object of a closed table. `position` starts at zero.
    pub fn take_closed(&mut self, position: &mut usize) -> Option<O> {
        assert!(self.size == 0, "the table is not closed");
        while let Some(slot) = self.slots.get_mut(*position) {
            *position += 1;
            if let Some(object) = slot.object.take() {
                return Some(object);
            }
        }
        None
    }

    fn allocate(&mut self) -> Result<Reservation> {
        let index = self.first_free.ok_or(svc::OUT_OF_HANDLES)?;
        let linear_id = self.next_linear_id;
        self.next_linear_id = if linear_id == MAX_LINEAR_ID {
            MIN_LINEAR_ID
        } else {
            linear_id + 1
        };
        let slot = &mut self.slots[usize::from(index)];
        let SlotState::Free { next } = slot.state else {
            unreachable!("the free list contains a slot in use");
        };
        slot.state = SlotState::Used { linear_id };
        self.first_free = next;
        self.count += 1;
        self.max_count = self.max_count.max(self.count);
        Ok(Reservation { index, linear_id })
    }

    fn free(&mut self, index: u16) -> Option<O> {
        let slot = &mut self.slots[usize::from(index)];
        slot.state = SlotState::Free {
            next: self.first_free,
        };
        self.first_free = Some(index);
        self.count -= 1;
        slot.object.take()
    }

    fn locate(&self, handle: Handle) -> Option<u16> {
        let linear_id = handle.0 >> INDEX_BITS;
        let index = handle.0 & INDEX_MASK;
        if index >= self.size.into() {
            return None;
        }
        // The two highest bits are always zero, so this also finds the pseudo
        // handles invalid.
        match self.slots[index as usize].state {
            SlotState::Used { linear_id: id } if u32::from(id) == linear_id => Some(index as u16),
            _ => None,
        }
    }

    pub fn add(&mut self, object: O) -> Result<Handle> {
        let reservation = self.allocate()?;
        self.slots[usize::from(reservation.index)].object = Some(object);
        Ok(reservation.handle())
    }

    /// Takes a slot for an object that is created later.
    pub fn reserve(&mut self) -> Result<Reservation> {
        self.allocate()
    }

    pub fn unreserve(&mut self, reservation: Reservation) {
        if usize::from(reservation.index) < self.size() {
            self.free(reservation.index);
        }
    }

    /// Makes a reserved handle valid. If the process has ended in the meantime,
    /// this returns the object.
    pub fn register(&mut self, reservation: Reservation, object: O) -> Result<Handle, O> {
        if usize::from(reservation.index) < self.size() {
            self.slots[usize::from(reservation.index)].object = Some(object);
            Ok(reservation.handle())
        } else {
            Err(object)
        }
    }

    /// Makes a handle invalid and returns its object.
    pub fn remove(&mut self, handle: Handle) -> Option<O> {
        let index = self.locate(handle)?;
        self.slots[usize::from(index)].object.as_ref()?;
        self.free(index)
    }

    /// Returns the object of a handle, which is not one of the pseudo handles.
    #[doc(alias = "GetObjectWithoutPseudoHandle")]
    pub fn get(&self, handle: Handle) -> Option<&O> {
        let index = self.locate(handle)?;
        self.slots[usize::from(index)].object.as_ref()
    }

    /// Returns the object in a slot with its handle.
    #[doc(alias = "GetObjectByIndex")]
    pub fn get_by_index(&self, index: usize) -> Option<(Handle, &O)> {
        let slot = self.slots[..self.size()].get(index)?;
        let SlotState::Used { linear_id } = slot.state else {
            return None;
        };
        Some((encode(index as u16, linear_id), slot.object.as_ref()?))
    }
}

impl<O> Default for HandleTable<O> {
    fn default() -> Self {
        Self::new()
    }
}

impl<O> fmt::Debug for HandleTable<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandleTable")
            .field("size", &self.size)
            .field("count", &self.count)
            .field("max_count", &self.max_count)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(size: i32) -> Box<HandleTable<u32>> {
        let mut table = Box::new(HandleTable::new());
        table.initialize(size).unwrap();
        table
    }

    #[test]
    fn handles_have_the_official_values() {
        let mut table = table(0);
        assert_eq!(table.add(10), Ok(Handle(0x83FF)));
        assert_eq!(table.add(11), Ok(Handle(0x1_03FE)));
        assert_eq!(table.get(Handle(0x83FF)), Some(&10));
        assert_eq!(table.remove(Handle(0x83FF)), Some(10));
        // The last free slot is used first.
        assert_eq!(table.add(12), Ok(Handle(0x1_83FF)));
        assert_eq!(table.get(Handle(0x83FF)), None);
        assert_eq!((table.len(), table.max_len()), (2, 2));
        assert_eq!(table.initialize(1025), Err(svc::OUT_OF_MEMORY));
    }

    #[test]
    fn wrong_handles_have_no_object() {
        let mut table = table(4);
        let handle = table.add(1).unwrap();
        for wrong in [
            Handle::INVALID,
            Handle::CURRENT_THREAD,
            Handle::CURRENT_PROCESS,
            Handle(handle.0 | 1 << 30),
            Handle(handle.0 | 1 << 31),
            Handle(handle.0 & INDEX_MASK),
            Handle(handle.0 - 1),
            Handle(handle.0 + 1),
            Handle(handle.0 + (1 << INDEX_BITS)),
            Handle(u32::MAX),
        ] {
            assert_eq!(
                (table.get(wrong).copied(), table.remove(wrong)),
                (None, None)
            );
        }
        assert_eq!(table.get_by_index(3), Some((handle, &1)));
        assert_eq!(table.get_by_index(4), None);
    }

    #[test]
    fn numbers_start_again_after_the_last_one() {
        let mut table = table(1);
        let first = table.add(0).unwrap();
        table.remove(first);
        for _ in 1..MAX_LINEAR_ID {
            let handle = table.add(1).unwrap();
            assert_eq!(table.get(first), None);
            table.remove(handle);
        }
        assert_eq!(table.add(2), Ok(first));
        assert_eq!(table.add(3), Err(svc::OUT_OF_HANDLES));
    }

    #[test]
    fn reserved_handles_become_valid_later() {
        let mut table = table(2);
        let reservation = table.reserve().unwrap();
        let handle = reservation.handle();
        assert_eq!(
            (table.get(handle).copied(), table.remove(handle)),
            (None, None)
        );
        assert_eq!(table.get_by_index(1), None);
        let other = table.reserve().unwrap();
        assert_eq!(table.reserve(), Err(svc::OUT_OF_HANDLES));
        table.unreserve(other);
        assert_eq!(table.register(reservation, 5), Ok(handle));
        assert_eq!(table.get(handle), Some(&5));
    }

    #[test]
    fn closed_tables_give_the_objects_back() {
        let mut table = table(8);
        let handles = [1, 2, 3].map(|object| table.add(object).unwrap());
        table.remove(handles[1]);
        let reservation = table.reserve().unwrap();
        table.close();
        assert_eq!(table.get(handles[0]), None);
        assert_eq!(table.add(4), Err(svc::OUT_OF_HANDLES));
        assert_eq!(table.register(reservation, 6), Err(6));
        let mut position = 0;
        let taken = core::iter::from_fn(|| table.take_closed(&mut position));
        assert_eq!(taken.collect::<Vec<_>>(), [3, 1]);
    }
}
