// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::borrow::Borrow;
use core::cmp::Ordering;

/// Why [`FixedMap::insert`] did not add an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsertError {
    Exists,
    Full,
}

/// A sorted map of at most `N` entries. Use `FixedMap<T, (), N>` as a set.
///
/// Entries sit in a sorted array, so a lookup is a binary search and iteration
/// is in key order.
#[derive(Clone, Debug)]
#[doc(alias = "FixedSet")]
#[doc(alias = "FixedTree")]
pub struct FixedMap<K, V, const N: usize> {
    // The first `len` entries are `Some` and sorted.
    entries: [Option<(K, V)>; N],
    len: usize,
}

impl<K: Ord, V, const N: usize> FixedMap<K, V, N> {
    pub const fn new() -> Self {
        Self {
            entries: [const { None }; N],
            len: 0,
        }
    }

    fn search<Q: Ord + ?Sized>(&self, key: &Q) -> Result<usize, usize>
    where
        K: Borrow<Q>,
    {
        self.entries[..self.len].binary_search_by(|entry| match entry {
            Some((k, _)) => k.borrow().cmp(key),
            None => Ordering::Greater,
        })
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[doc(alias = "find")]
    pub fn get<Q: Ord + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        let index = self.search(key).ok()?;
        self.entries[index].as_ref().map(|(_, value)| value)
    }

    pub fn get_mut<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        let index = self.search(key).ok()?;
        self.entries[index].as_mut().map(|(_, value)| value)
    }

    pub fn contains_key<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.search(key).is_ok()
    }

    /// Adds an entry. An existing entry with the same key stays as it is.
    pub fn insert(&mut self, key: K, value: V) -> Result<(), InsertError> {
        let Err(index) = self.search(&key) else {
            return Err(InsertError::Exists);
        };
        if self.len == N {
            return Err(InsertError::Full);
        }
        self.entries[self.len] = Some((key, value));
        self.entries[index..=self.len].rotate_right(1);
        self.len += 1;
        Ok(())
    }

    #[doc(alias = "erase")]
    pub fn remove<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        let index = self.search(key).ok()?;
        self.entries[index..self.len].rotate_left(1);
        self.len -= 1;
        self.entries[self.len].take().map(|(_, value)| value)
    }

    pub fn clear(&mut self) {
        self.entries.fill_with(|| None);
        self.len = 0;
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&K, &V)> {
        self.entries
            .iter()
            .flatten()
            .map(|(key, value)| (key, value))
    }

    pub fn iter_mut(&mut self) -> impl DoubleEndedIterator<Item = (&K, &mut V)> {
        self.entries
            .iter_mut()
            .flatten()
            .map(|(key, value)| (&*key, value))
    }
}

impl<K: Ord, V, const N: usize> Default for FixedMap<K, V, N> {
    fn default() -> Self {
        Self::new()
    }
}
