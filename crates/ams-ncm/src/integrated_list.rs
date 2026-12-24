// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use alloc::vec::Vec;

use ams_results::{Error, Result};

/// Several storages or databases that look like one. Those with a lower number come first.
pub struct IntegratedList<T: ?Sized> {
    entries: Vec<(u8, Arc<T>)>,
}

impl<T: ?Sized> IntegratedList<T> {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Adds an entry, or replaces the one with the same number.
    pub fn add(&mut self, number: u8, interface: Arc<T>) {
        match self
            .entries
            .binary_search_by_key(&number, |&(number, _)| number)
        {
            Ok(index) => self.entries[index].1 = interface,
            Err(index) => self.entries.insert(index, (number, interface)),
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.entries.iter().map(|(_, interface)| &**interface)
    }

    /// Returns the first success or the last error. An empty list has the error `empty`.
    pub fn try_each<R>(&self, empty: Error, mut f: impl FnMut(&T) -> Result<R>) -> Result<R> {
        let mut result = Err(empty);
        for interface in self.iter() {
            result = f(interface);
            if result.is_ok() {
                break;
            }
        }
        result
    }
}
