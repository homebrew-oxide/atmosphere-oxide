// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use ams_dd::DataCache;
use ams_exo_se::DeviceList;
use ams_exo_soc::DmaMemory;

/// The memory behind the data cache.
///
/// Data gets here when the driver flushes it, and it gets back when the driver
/// invalidates the cache. So a driver that forgets to do so fails its tests.
/// Clones share the memory.
#[derive(Clone, Debug, Default)]
pub struct ModelMemory {
    bytes: Rc<RefCell<HashMap<u32, u8>>>,
    regions: Rc<RefCell<Vec<u64>>>,
}

/// Buffers of the host can be anywhere, but devices have only 32 address bits.
/// The highest four of them stand for one region of the host's addresses.
const REGION_BITS: u32 = 28;

impl ModelMemory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads memory as a device does.
    ///
    /// # Panics
    ///
    /// Panics if the program has never flushed something to there.
    pub fn read(&self, address: u32, size: usize) -> Vec<u8> {
        let bytes = self.bytes.borrow();
        let addresses = (address..).take(size);
        let load = |address| *bytes.get(&address).expect("device reads unknown memory");
        addresses.map(load).collect()
    }

    /// Writes memory as a device does.
    pub fn write(&self, address: u32, data: &[u8]) {
        let addresses = address..;
        let data = data.iter().copied();
        self.bytes.borrow_mut().extend(addresses.zip(data));
    }

    /// Returns a list that is in this memory.
    #[allow(unsafe_code)]
    pub fn device_list(&self, address: u32) -> DeviceList {
        // SAFETY: Only a model uses the list, and it knows no other memory than
        // this.
        unsafe { DeviceList::new(address) }
    }

    fn device_address(&self, buffer: *const u8) -> u32 {
        let address = buffer.addr() as u64;
        let region = address >> REGION_BITS;
        let mut regions = self.regions.borrow_mut();
        let known = regions.iter().position(|known| *known == region);
        let index = known.unwrap_or_else(|| {
            regions.push(region);
            regions.len() - 1
        });
        assert!(index < 15, "too many regions");
        // Region zero stays unused, so that no buffer is at address zero.
        (index as u32 + 1) << REGION_BITS | (address as u32 & ((1 << REGION_BITS) - 1))
    }
}

impl DataCache for ModelMemory {
    fn store(&self, buffer: &[u8]) {
        self.write(self.device_address(buffer.as_ptr()), buffer);
    }

    fn flush(&self, buffer: &[u8]) {
        self.store(buffer);
    }

    fn invalidate(&self, buffer: &mut [u8]) {
        let data = self.read(self.device_address(buffer.as_ptr()), buffer.len());
        buffer.copy_from_slice(&data);
    }
}

// SAFETY: The models are the only devices that get these addresses. They use
// them with this type and never access the memory of the host.
#[allow(unsafe_code)]
unsafe impl DmaMemory for ModelMemory {
    fn address(&self, buffer: *const u8) -> u64 {
        self.device_address(buffer).into()
    }

    fn synchronize(&self) {}
}
