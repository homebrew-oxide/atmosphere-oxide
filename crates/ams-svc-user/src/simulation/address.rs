// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Addresses in messages, which have fewer bits than pointers of the host.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use super::memory::PAGE_SIZE;

/// The size of the address space of the console in bits.
const ADDRESS_BITS: u32 = 39;

/// The real pages behind the ones in descriptors, where they differ.
static PAGES: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());

/// Returns the address of memory for a descriptor of a message.
///
/// Descriptors have 39 bits for an address. That is enough on the console, but not on every host.
/// So the simulation remembers the rest, for [`descriptor_pointer`].
pub fn descriptor_address(memory: *const [u8]) -> u64 {
    let address = memory.cast::<u8>().expose_provenance();
    let short = |address: usize| address & ((1 << ADDRESS_BITS) - 1);
    let mut pages = PAGES.lock().unwrap_or_else(PoisonError::into_inner);
    let first = address / PAGE_SIZE * PAGE_SIZE;
    for page in (first..address + memory.len()).step_by(PAGE_SIZE) {
        pages.insert(short(page), page);
    }
    short(address) as u64
}

/// Returns a pointer to the memory at the address in a descriptor of a message.
pub fn descriptor_pointer(address: u64) -> *mut u8 {
    let (address, offset) = (address as usize, address as usize % PAGE_SIZE);
    let pages = PAGES.lock().unwrap_or_else(PoisonError::into_inner);
    // A test can also send addresses that it did not get from `descriptor_address`.
    let address = pages
        .get(&(address - offset))
        .map_or(address, |page| page + offset);
    core::ptr::with_exposed_provenance_mut(address)
}
