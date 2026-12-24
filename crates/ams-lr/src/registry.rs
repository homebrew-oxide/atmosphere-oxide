// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;

use ams_ncm_types::ProgramId;
use ams_results::{Result, lr, ncm};

/// Values with a key, and with the program that they belong to.
#[doc(alias("RegisteredData", "LocationRedirector", "BoundedMap"))]
pub struct Registry<K, V> {
    entries: Vec<Entry<K, V>>,
    capacity: usize,
}

struct Entry<K, V> {
    key: K,
    owner_id: ProgramId,
    value: V,
}

impl<K: Copy + PartialEq, V> Registry<K, V> {
    pub const fn new(capacity: usize) -> Self {
        Self {
            entries: Vec::new(),
            capacity,
        }
    }

    pub fn find(&self, key: K) -> Option<&V> {
        let entry = self.entries.iter().find(|entry| entry.key == key)?;
        Some(&entry.value)
    }

    pub fn is_full(&self) -> bool {
        self.entries.len() >= self.capacity
    }

    /// Adds a value, or replaces the one with the same key.
    ///
    /// # Errors
    ///
    /// [`TOO_MANY_REGISTERED_PATHS`](lr::TOO_MANY_REGISTERED_PATHS) if there is no room.
    #[doc(alias("Register", "SetRedirection", "InsertOrAssign"))]
    pub fn insert(&mut self, key: K, owner_id: ProgramId, value: V) -> Result {
        let entry = Entry {
            key,
            owner_id,
            value,
        };
        if let Some(old) = self.entries.iter_mut().find(|entry| entry.key == key) {
            *old = entry;
            return Ok(());
        }
        if self.is_full() {
            return Err(lr::TOO_MANY_REGISTERED_PATHS);
        }
        self.entries
            .try_reserve(1)
            .map_err(|_| ncm::ALLOCATION_FAILED)?;
        self.entries.push(entry);
        Ok(())
    }

    #[doc(alias("Unregister", "EraseRedirection"))]
    pub fn remove(&mut self, key: K) {
        self.entries.retain(|entry| entry.key != key);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn retain(&mut self, mut is_kept: impl FnMut(&V) -> bool) {
        self.entries.retain(|entry| is_kept(&entry.value));
    }

    #[doc(alias("ClearExcluding", "ClearRedirectionsExcludingOwners"))]
    #[doc(alias = "UnregisterOwnerProgram")]
    pub fn retain_owners(&mut self, mut is_kept: impl FnMut(ProgramId) -> bool) {
        self.entries.retain(|entry| is_kept(entry.owner_id));
    }
}
