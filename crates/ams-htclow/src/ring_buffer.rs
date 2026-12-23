// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::Result;
use ams_results::htclow::{
    CHANNEL_BUFFER_HAS_NOT_ENOUGH_DATA, CHANNEL_BUFFER_OVERFLOW, CHANNEL_CANNOT_DISCARD,
};

/// The state of a ring buffer. The memory comes with every call.
#[derive(Debug, Default)]
pub(crate) struct RingBuffer {
    size: usize,
    data_size: usize,
    offset: usize,
    can_discard: bool,
}

impl RingBuffer {
    pub const fn new(size: usize) -> Self {
        Self {
            size,
            data_size: 0,
            offset: 0,
            can_discard: false,
        }
    }

    /// A buffer that is full from the start.
    #[doc(alias = "InitializeForReadOnly")]
    pub const fn full(size: usize) -> Self {
        Self {
            data_size: size,
            ..Self::new(size)
        }
    }

    pub const fn size(&self) -> usize {
        self.size
    }

    pub const fn data_size(&self) -> usize {
        self.data_size
    }

    pub const fn free_size(&self) -> usize {
        self.size - self.data_size
    }

    pub fn write(&mut self, memory: &mut [u8], data: &[u8]) -> Result {
        if data.len() > self.free_size() {
            return Err(CHANNEL_BUFFER_OVERFLOW);
        }
        if data.is_empty() {
            return Ok(());
        }
        let memory = &mut memory[..self.size];
        let position = (self.offset + self.data_size) % self.size;
        let (first, second) = data.split_at(data.len().min(self.size - position));
        memory[position..][..first.len()].copy_from_slice(first);
        memory[..second.len()].copy_from_slice(second);
        self.data_size += data.len();
        Ok(())
    }

    /// Copies the oldest bytes, which stay in the buffer until [`Self::discard`].
    pub fn copy(&mut self, memory: &[u8], out: &mut [u8]) -> Result {
        if out.len() > self.data_size {
            return Err(CHANNEL_BUFFER_HAS_NOT_ENOUGH_DATA);
        }
        let memory = &memory[..self.size];
        let first_size = out.len().min(self.size - self.offset);
        let (first, second) = out.split_at_mut(first_size);
        first.copy_from_slice(&memory[self.offset..][..first.len()]);
        second.copy_from_slice(&memory[..second.len()]);
        self.can_discard = true;
        Ok(())
    }

    /// Removes the bytes of the last [`Self::copy`].
    pub fn discard(&mut self, size: usize) -> Result {
        if !self.can_discard {
            return Err(CHANNEL_CANNOT_DISCARD);
        }
        if size > self.data_size {
            return Err(CHANNEL_BUFFER_HAS_NOT_ENOUGH_DATA);
        }
        if size > 0 {
            self.offset = (self.offset + size) % self.size;
            self.data_size -= size;
        }
        self.can_discard = false;
        Ok(())
    }

    pub fn read(&mut self, memory: &[u8], out: &mut [u8]) -> Result {
        self.copy(memory, out)?;
        self.discard(out.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_order_around_the_end() {
        let mut memory = [0; 7];
        let mut ring = RingBuffer::new(memory.len());
        let mut next_in = 0u8;
        let mut next_out = 0u8;
        for step in 0..200 {
            let mut data = [0; 7];
            let count = (step * 5 + 3) % (ring.free_size() + 1);
            for byte in &mut data[..count] {
                *byte = next_in;
                next_in = next_in.wrapping_add(1);
            }
            ring.write(&mut memory, &data[..count]).unwrap();
            let mut out = [0; 7];
            let count = (step * 3 + 1) % (ring.data_size() + 1);
            ring.read(&memory, &mut out[..count]).unwrap();
            for byte in &out[..count] {
                assert_eq!(*byte, next_out);
                next_out = next_out.wrapping_add(1);
            }
        }
        assert!(next_out > 7);
    }

    #[test]
    fn refuses_too_much() {
        let mut memory = [0; 4];
        let mut ring = RingBuffer::new(4);
        assert_eq!(
            ring.write(&mut memory, &[0; 5]),
            Err(CHANNEL_BUFFER_OVERFLOW)
        );
        ring.write(&mut memory, &[1, 2, 3]).unwrap();
        assert_eq!(
            ring.write(&mut memory, &[0; 2]),
            Err(CHANNEL_BUFFER_OVERFLOW)
        );
        assert_eq!(
            ring.copy(&memory, &mut [0; 4]),
            Err(CHANNEL_BUFFER_HAS_NOT_ENOUGH_DATA)
        );
        assert_eq!(ring.discard(1), Err(CHANNEL_CANNOT_DISCARD));
        ring.copy(&memory, &mut [0; 2]).unwrap();
        ring.discard(2).unwrap();
        assert_eq!(ring.discard(1), Err(CHANNEL_CANNOT_DISCARD));
        assert_eq!(ring.data_size(), 1);
    }

    #[test]
    fn without_memory_nothing_fits() {
        let mut ring = RingBuffer::default();
        assert_eq!(ring.write(&mut [], &[1]), Err(CHANNEL_BUFFER_OVERFLOW));
        assert_eq!(ring.write(&mut [], &[]), Ok(()));
        assert_eq!(ring.read(&[], &mut []), Ok(()));
        assert_eq!(
            ring.read(&[], &mut [0]),
            Err(CHANNEL_BUFFER_HAS_NOT_ENOUGH_DATA)
        );
    }
}
