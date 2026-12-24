// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Addresses that always keep their value.

use ams_dmnt::FrozenAddressEntry;
use ams_results::Result;
use ams_results::dmnt::cheat::{FROZEN_ADDRESS_NOT_FOUND, FROZEN_ADDRESS_OUT_OF_RESOURCE};

#[doc(alias = "MaxFrozenAddressCount")]
const MAX_ADDRESSES: usize = 0x80;

/// The frozen addresses in ascending order.
#[derive(Clone, Debug)]
#[doc(alias = "FrozenAddressMap")]
pub struct FrozenAddresses {
    entries: [FrozenAddressEntry; MAX_ADDRESSES],
    count: usize,
}

impl FrozenAddresses {
    pub const fn new() -> Self {
        Self {
            entries: [FrozenAddressEntry::new(0, 0, 0); MAX_ADDRESSES],
            count: 0,
        }
    }

    pub fn clear(&mut self) {
        self.count = 0;
    }

    pub fn entries(&self) -> &[FrozenAddressEntry] {
        &self.entries[..self.count]
    }

    fn position(&self, address: u64) -> Result<usize, usize> {
        self.entries()
            .binary_search_by_key(&address, |entry| entry.address)
    }

    pub fn get(&self, address: u64) -> Option<&FrozenAddressEntry> {
        Some(&self.entries[self.position(address).ok()?])
    }

    /// Adds an address that is not in the list.
    pub fn insert(&mut self, entry: FrozenAddressEntry) -> Result {
        if self.count == MAX_ADDRESSES {
            return Err(FROZEN_ADDRESS_OUT_OF_RESOURCE);
        }
        if let Err(position) = self.position(entry.address) {
            self.entries.copy_within(position..self.count, position + 1);
            self.entries[position] = entry;
            self.count += 1;
        }
        Ok(())
    }

    pub fn remove(&mut self, address: u64) -> Result {
        let position = self
            .position(address)
            .map_err(|_| FROZEN_ADDRESS_NOT_FOUND)?;
        self.entries.copy_within(position + 1..self.count, position);
        self.count -= 1;
        Ok(())
    }

    /// Changes the values of the addresses in a range that somebody wrote to. `copy` copies the new
    /// bytes from an offset in the range.
    pub fn update(&mut self, address: u64, size: usize, copy: impl Fn(usize, &mut [u8])) {
        let end = address.wrapping_add(size as u64);
        let entries = self.entries[..self.count].iter_mut();
        for entry in entries.take_while(|entry| entry.address < end) {
            if entry.address < address {
                continue;
            }
            let offset = (entry.address - address) as usize;
            let mut bytes = entry.value.value.to_le_bytes();
            let count = bytes.len().min(size - offset);
            copy(offset, &mut bytes[..count]);
            entry.value.value = u64::from_le_bytes(bytes);
        }
    }
}
