// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The state of the clocks in memory that the time service shares.

use core::sync::atomic::{
    AtomicU32,
    Ordering::{Acquire, Relaxed},
    fence,
};

use ams_os::SharedMemory;
use ams_results::Result;
use ams_svc_user::{MemoryPermission, OwnedHandle};
use bytemuck::Pod;

const SIZE: usize = 0x1000;
const WORDS: usize = SIZE / size_of::<u32>();

/// The mapped memory.
#[derive(Debug)]
pub struct ClockMemory(SharedMemory);

impl ClockMemory {
    pub fn new(handle: OwnedHandle) -> Result<Self> {
        let mut memory = SharedMemory::from_handle(handle, SIZE);
        memory.map(MemoryPermission::READ)?;
        Ok(Self(memory))
    }

    fn words(&self) -> &[AtomicU32; WORDS] {
        let memory = self.0.memory().expect("the memory is mapped");
        // SAFETY: The mapping has this size, is aligned to a page and lasts as long as `self`. Only
        // atomic loads access it, which are fine in memory that is read-only and that the service
        // changes.
        unsafe { &*memory.cast() }
    }

    /// Reads one of the two copies of a value that the service writes in turns. The counter in
    /// front of them tells which one is complete.
    pub fn read<T: Pod>(&self, offset: usize) -> T {
        const COPIES: usize = 2;

        let start = offset / size_of::<u32>();
        let words = &self.words()[start..];
        let (counter, copies) = (&words[0], &words[COPIES..]);
        let size = size_of::<T>() / size_of::<u32>();
        loop {
            let count = counter.load(Acquire);
            let copy = &copies[count as usize % COPIES * size..][..size];
            let mut value = T::zeroed();
            let target: &mut [[u8; 4]] =
                bytemuck::cast_slice_mut(bytemuck::bytes_of_mut(&mut value));
            for (target, word) in target.iter_mut().zip(copy) {
                *target = word.load(Relaxed).to_le_bytes();
            }
            fence(Acquire);
            if counter.load(Relaxed) == count {
                return value;
            }
        }
    }
}
