// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Looking at memory that may not exist.

use ams_svc::{MemoryInfo, MemoryPermission};

/// The memory of the program.
pub trait Memory {
    fn query(&self, address: u64) -> Option<MemoryInfo>;

    /// Copies readable memory and returns how much there was. It stops where the kind of memory
    /// changes.
    fn read(&self, address: u64, buffer: &mut [u8]) -> usize;

    /// Returns the value at an address.
    fn read_u64s<const N: usize>(&self, address: u64) -> Option<[u64; N]> {
        let mut words = [0; N];
        let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut words);
        let size = bytes.len();
        (self.read(address, bytes) == size).then_some(words)
    }
}

/// Returns how many bytes from an address on can be read, up to `size`.
fn readable_size(info: &MemoryInfo, address: u64, size: usize) -> usize {
    if !info.permission.contains(MemoryPermission::READ) {
        return 0;
    }
    let left = info
        .base_address
        .wrapping_add(info.size)
        .wrapping_sub(address);
    size.min(usize::try_from(left).unwrap_or(usize::MAX))
}

#[cfg(target_os = "horizon")]
#[derive(Debug)]
pub struct OwnMemory;

#[cfg(target_os = "horizon")]
impl Memory for OwnMemory {
    fn query(&self, address: u64) -> Option<MemoryInfo> {
        let (info, _) = ams_svc_user::query_memory(address as usize).ok()?;
        Some(info)
    }

    fn read(&self, address: u64, buffer: &mut [u8]) -> usize {
        let Some(info) = self.query(address) else {
            return 0;
        };
        let size = readable_size(&info, address, buffer.len());
        let source = core::ptr::with_exposed_provenance::<u8>(address as usize);
        for (at, byte) in buffer[..size].iter_mut().enumerate() {
            // SAFETY: the kernel says that this memory can be read. Volatile reads cope with other
            // threads that still write to it.
            *byte = unsafe { source.wrapping_add(at).read_volatile() };
        }
        size
    }
}

#[cfg(test)]
pub mod testing {
    extern crate std;

    use std::vec::Vec;

    use ams_svc::{MemoryInfo, MemoryPermission, MemoryState};

    use super::{Memory, readable_size};

    /// Memory for tests, as a list of regions with their content.
    #[derive(Default)]
    pub struct FakeMemory(Vec<(MemoryInfo, Vec<u8>)>);

    impl FakeMemory {
        pub fn add(
            &mut self,
            base_address: u64,
            state: MemoryState,
            permission: MemoryPermission,
            content: Vec<u8>,
        ) {
            let info = MemoryInfo {
                base_address,
                size: content.len() as u64,
                state,
                permission,
                ..Default::default()
            };
            self.0.push((info, content));
        }

        pub fn write_u64s(&mut self, address: u64, words: &[u64]) {
            let (info, content) = self.region_mut(address);
            let start = (address - info.base_address) as usize;
            let bytes: &[u8] = bytemuck::cast_slice(words);
            content[start..start + bytes.len()].copy_from_slice(bytes);
        }

        fn region_mut(&mut self, address: u64) -> &mut (MemoryInfo, Vec<u8>) {
            self.0
                .iter_mut()
                .find(|(info, _)| {
                    (info.base_address..info.base_address + info.size).contains(&address)
                })
                .expect("no memory at the address")
        }
    }

    impl Memory for FakeMemory {
        fn query(&self, address: u64) -> Option<MemoryInfo> {
            let regions = self.0.iter().map(|(info, _)| info);
            let containing = |info: &&MemoryInfo| {
                (info.base_address..info.base_address + info.size).contains(&address)
            };
            Some(
                regions
                    .clone()
                    .find(containing)
                    .copied()
                    .unwrap_or(MemoryInfo {
                        base_address: address & !0xFFF,
                        size: 0x1000,
                        state: MemoryState::FREE,
                        ..Default::default()
                    }),
            )
        }

        fn read(&self, address: u64, buffer: &mut [u8]) -> usize {
            let info = self.query(address).unwrap();
            let size = readable_size(&info, address, buffer.len());
            if size != 0 {
                let (_, content) = self
                    .0
                    .iter()
                    .find(|(region, _)| region.base_address == info.base_address)
                    .unwrap();
                let start = (address - info.base_address) as usize;
                buffer[..size].copy_from_slice(&content[start..start + size]);
            }
            size
        }
    }
}
