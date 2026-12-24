// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Lends memory of the applets to other modules of the system.
//!
//! This program counts as an applet, so the kernel takes the shared memory that it creates from the
//! applets. The modules of the system have too little memory for some tasks.

#![no_std]
#![forbid(unsafe_code)]

use ams_memlet::IMemletService;
use ams_os::SharedMemory;
use ams_results::{Result, os};
use ams_sf::OutMoveHandle;
use ams_svc::MemoryPermission;

const MIB: u64 = 1 << 20;
const MAX_SIZE: u64 = 128 * MIB;

#[derive(Clone, Copy, Debug)]
pub struct Service;

impl IMemletService for Service {
    fn create_applet_shared_memory(&self, desired_size: u64) -> Result<(u64, OutMoveHandle)> {
        let (size, memory) = create_largest(desired_size, |size| {
            let permission = MemoryPermission::READ_WRITE;
            SharedMemory::create(size as usize, permission, permission)
        })?;
        Ok((size, memory.into_handle().into()))
    }
}

/// Tries smaller and smaller sizes until `create` succeeds.
fn create_largest<T>(
    desired_size: u64,
    mut create: impl FnMut(u64) -> Result<T>,
) -> Result<(u64, T)> {
    if !desired_size.is_multiple_of(MIB) || desired_size > MAX_SIZE {
        return Err(os::INVALID_PARAMETER);
    }
    (1..=desired_size / MIB)
        .rev()
        .map(|count| count * MIB)
        .find_map(|size| Some((size, create(size).ok()?)))
        .ok_or(os::OUT_OF_MEMORY)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the result and the number of attempts when only `available` bytes are left.
    fn create_with(available: u64, desired_size: u64) -> (Result<u64>, usize) {
        let mut attempts = 0;
        let result = create_largest(desired_size, |size| {
            attempts += 1;
            match size <= available {
                true => Ok(()),
                false => Err(os::OUT_OF_MEMORY),
            }
        });
        (result.map(|(size, ())| size), attempts)
    }

    #[test]
    fn takes_the_largest_size_that_is_left() {
        assert_eq!(create_with(MAX_SIZE, MAX_SIZE), (Ok(MAX_SIZE), 1));
        assert_eq!(create_with(5 * MIB + 1, 32 * MIB), (Ok(5 * MIB), 28));
        assert_eq!(create_with(MIB, 2 * MIB), (Ok(MIB), 2));
    }

    #[test]
    fn fails_when_nothing_is_left() {
        let error = Err(os::OUT_OF_MEMORY);
        assert_eq!(create_with(MIB - 1, 3 * MIB), (error, 3));
        assert_eq!(create_with(MAX_SIZE, 0), (error, 0));
    }

    #[test]
    fn refuses_other_sizes_without_an_attempt() {
        let error = Err(os::INVALID_PARAMETER);
        for size in [1, MIB - 1, MIB + 0x1000, MAX_SIZE + MIB, u64::MAX] {
            assert_eq!(create_with(u64::MAX, size), (error, 0));
        }
    }
}
