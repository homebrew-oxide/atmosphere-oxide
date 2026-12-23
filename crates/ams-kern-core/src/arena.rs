// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Storage for values that refer to each other by index.
//!
//! A link between two values is an [`Index`], which is only meaningful together
//! with the storage. Outside of this crate, values are named by an [`Id`]. It
//! also has the generation of the slot, so an identifier that outlives its value
//! is detected instead of reaching the next value in the same slot.

use core::fmt;
use core::hash::{Hash, Hasher};
use core::marker::PhantomData;
use core::num::NonZeroU32;

const INDEX_BITS: u32 = 16;
const GENERATION_BITS: u32 = 15;
const MAX_GENERATION: u16 = (1 << GENERATION_BITS) - 1;

/// The position of a value in its storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Index(u16);

impl Index {
    fn new(index: usize) -> Self {
        assert!(index < usize::from(u16::MAX), "index does not fit");
        Self(index as u16)
    }

    pub const fn get(self) -> usize {
        self.0 as usize
    }
}

/// An optional [`Index`] in two bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Link(u16);

impl Link {
    pub const NONE: Self = Self(u16::MAX);

    pub const fn get(self) -> Option<Index> {
        match self {
            Self::NONE => None,
            Self(index) => Some(Index(index)),
        }
    }
}

impl From<Index> for Link {
    fn from(index: Index) -> Self {
        Self(index.0)
    }
}

impl From<Option<Index>> for Link {
    fn from(index: Option<Index>) -> Self {
        index.map_or(Self::NONE, Self::from)
    }
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

/// The name of a value in a [`Table`] or an [`Arena`].
pub struct Id<T> {
    /// The generation above the index plus one. Bit 31 is always clear.
    raw: NonZeroU32,
    marker: PhantomData<fn() -> T>,
}

impl<T> Id<T> {
    /// A bit that [`Id::to_raw`] never uses.
    pub const SPARE_BIT: u32 = 1 << 31;

    fn new(index: Index, generation: u16) -> Self {
        let raw = u32::from(generation) << INDEX_BITS | (u32::from(index.0) + 1);
        Self {
            raw: NonZeroU32::new(raw).expect("the index is offset by one"),
            marker: PhantomData,
        }
    }

    /// Returns the name that the first value in a slot gets.
    ///
    /// # Panics
    ///
    /// Panics if `index` does not fit.
    pub fn first(index: usize) -> Self {
        Self::new(Index::new(index), 0)
    }

    /// Returns the slot of the value.
    pub const fn index(self) -> usize {
        self.position().get()
    }

    pub(crate) const fn position(self) -> Index {
        Index((self.raw.get() as u16).wrapping_sub(1))
    }

    const fn generation(self) -> u16 {
        (self.raw.get() >> INDEX_BITS) as u16
    }

    /// Returns a number that is not zero and stands for this identifier.
    pub const fn to_raw(self) -> u32 {
        self.raw.get()
    }

    /// Reverses [`Id::to_raw`]. Returns `None` for zero.
    ///
    /// Any other number gives an identifier. One that was never handed out
    /// matches no value.
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match NonZeroU32::new(raw & !Self::SPARE_BIT) {
            Some(raw) => Some(Self {
                raw,
                marker: PhantomData,
            }),
            None => None,
        }
    }
}

impl<T> Clone for Id<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Id<T> {}

impl<T> PartialEq for Id<T> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl<T> Eq for Id<T> {}

impl<T> Hash for Id<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.raw.hash(state);
    }
}

impl<T> fmt::Debug for Id<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}.{}", self.index(), self.generation())
    }
}

/// The memory for one value.
#[derive(Debug)]
pub struct Slot<T> {
    value: Option<T>,
    generation: u16,
    next_free: Link,
}

impl<T> Slot<T> {
    pub const VACANT: Self = Self {
        value: None,
        generation: 0,
        next_free: Link::NONE,
    };
}

/// Values in slots that the caller chooses.
#[derive(Debug)]
pub struct Table<T: 'static> {
    slots: &'static mut [Slot<T>],
}

impl<T> Table<T> {
    /// Uses vacant slots as storage.
    pub fn new(slots: &'static mut [Slot<T>]) -> Self {
        Self { slots }
    }

    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Puts a value into a slot.
    ///
    /// # Panics
    ///
    /// Panics if the slot is in use.
    pub fn insert(&mut self, index: usize, value: T) -> Id<T> {
        let slot = &mut self.slots[index];
        assert!(slot.value.is_none(), "slot is in use");
        slot.value = Some(value);
        Id::new(Index::new(index), slot.generation)
    }

    /// Takes a value out of its slot.
    ///
    /// # Panics
    ///
    /// Panics if the value is already gone.
    pub fn remove(&mut self, id: Id<T>) -> T {
        let slot = &mut self.slots[id.index()];
        assert_eq!(slot.generation, id.generation(), "stale identifier");
        slot.generation = (slot.generation + 1) & MAX_GENERATION;
        slot.value.take().expect("slot is empty")
    }

    pub fn get(&self, id: Id<T>) -> Option<&T> {
        let slot = self.slots.get(id.index())?;
        slot.value
            .as_ref()
            .filter(|_| slot.generation == id.generation())
    }

    pub fn get_mut(&mut self, id: Id<T>) -> Option<&mut T> {
        let slot = self.slots.get_mut(id.index())?;
        slot.value
            .as_mut()
            .filter(|_| slot.generation == id.generation())
    }

    pub fn iter(&self) -> impl Iterator<Item = (Id<T>, &T)> {
        self.slots.iter().enumerate().filter_map(|(index, slot)| {
            let value = slot.value.as_ref()?;
            Some((Id::new(Index::new(index), slot.generation), value))
        })
    }

    pub(crate) fn id(&self, index: Index) -> Id<T> {
        Id::new(index, self.slots[index.get()].generation)
    }

    pub(crate) fn at(&self, index: Index) -> &T {
        self.slots[index.get()]
            .value
            .as_ref()
            .expect("link to an empty slot")
    }

    pub(crate) fn at_mut(&mut self, index: Index) -> &mut T {
        self.slots[index.get()]
            .value
            .as_mut()
            .expect("link to an empty slot")
    }

    /// Returns the position of a value.
    ///
    /// # Panics
    ///
    /// Panics if the value is gone.
    #[track_caller]
    pub(crate) fn locate(&self, id: Id<T>) -> Index {
        assert!(self.get(id).is_some(), "stale identifier {id:?}");
        id.position()
    }
}

/// Values in slots that the storage chooses.
#[derive(Debug)]
pub struct Arena<T: 'static> {
    table: Table<T>,
    first_free: Link,
}

impl<T> Arena<T> {
    /// Uses vacant slots as storage.
    pub fn new(slots: &'static mut [Slot<T>]) -> Self {
        let mut first_free = Link::NONE;
        for (index, slot) in slots.iter_mut().enumerate().rev() {
            slot.next_free = first_free;
            first_free = Index::new(index).into();
        }
        Self {
            table: Table::new(slots),
            first_free,
        }
    }

    pub(crate) fn insert(&mut self, value: T) -> Option<Index> {
        let index = self.first_free.get()?;
        self.table.insert(index.get(), value);
        self.first_free = self.table.slots[index.get()].next_free;
        Some(index)
    }

    pub(crate) fn remove(&mut self, index: Index) -> T {
        let value = self.table.remove(self.table.id(index));
        self.table.slots[index.get()].next_free = self.first_free;
        self.first_free = index.into();
        value
    }

    pub(crate) fn id(&self, index: Index) -> Id<T> {
        self.table.id(index)
    }

    pub(crate) fn at(&self, index: Index) -> &T {
        self.table.at(index)
    }

    pub(crate) fn at_mut(&mut self, index: Index) -> &mut T {
        self.table.at_mut(index)
    }

    #[track_caller]
    pub(crate) fn locate(&self, id: Id<T>) -> Index {
        self.table.locate(id)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.table.iter().count()
    }
}

#[cfg(test)]
pub(crate) fn leak_slots<T>(count: usize) -> &'static mut [Slot<T>] {
    Vec::leak((0..count).map(|_| Slot::VACANT).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_identifiers_do_not_match() {
        let mut table = Table::new(leak_slots(4));
        let first = table.insert(2, 'a');
        assert_eq!(first.index(), 2);
        assert_eq!(table.get(first), Some(&'a'));
        assert_eq!(table.remove(first), 'a');
        let second = table.insert(2, 'b');
        assert_ne!(first, second);
        assert_eq!(table.get(first), None);
        assert_eq!(table.get(second), Some(&'b'));
        assert_eq!(table.iter().collect::<Vec<_>>(), [(second, &'b')]);
    }

    #[test]
    fn identifiers_survive_the_raw_form() {
        let mut table = Table::new(leak_slots(1));
        for _ in 0..=u32::from(MAX_GENERATION) + 1 {
            let id = table.insert(0, ());
            assert_eq!(Id::from_raw(id.to_raw()), Some(id));
            assert_eq!(Id::from_raw(id.to_raw() | Id::<()>::SPARE_BIT), Some(id));
            assert_eq!(id.to_raw() & Id::<()>::SPARE_BIT, 0);
            table.remove(id);
        }
        assert_eq!(Id::<()>::from_raw(0), None);
        let unknown = Id::from_raw(0x7FFF_0000).unwrap();
        assert_eq!(table.get(unknown), None);
    }

    #[test]
    fn arenas_reuse_free_slots() {
        let mut arena = Arena::new(leak_slots(2));
        let a = arena.insert('a').unwrap();
        let b = arena.insert('b').unwrap();
        assert_eq!(arena.insert('c'), None);
        assert_eq!(arena.remove(a), 'a');
        let c = arena.insert('c').unwrap();
        assert_eq!(c, a);
        assert_eq!((*arena.at(b), *arena.at(c)), ('b', 'c'));
    }
}
