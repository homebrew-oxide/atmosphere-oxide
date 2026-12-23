// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::Error;

/// Memory for the packages and files, which all stay until the end.
#[derive(Debug)]
#[doc(alias = "AllocateAligned")]
pub struct Heap<'a> {
    rest: &'a mut [u8],
}

impl<'a> Heap<'a> {
    pub const fn new(memory: &'a mut [u8]) -> Self {
        Self { rest: memory }
    }

    /// Takes memory with anything in it.
    pub fn allocate(&mut self, size: usize, alignment: usize) -> Result<&'a mut [u8], Error> {
        let padding = self.rest.as_ptr().align_offset(alignment);
        let end = padding.checked_add(size).ok_or(Error::OutOfMemory)?;
        if end > self.rest.len() {
            return Err(Error::OutOfMemory);
        }
        let (taken, rest) = core::mem::take(&mut self.rest).split_at_mut(end);
        self.rest = rest;
        Ok(&mut taken[padding..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_and_stops_at_the_end() {
        #[repr(align(64))]
        struct Memory([u8; 256]);
        let mut memory = Memory([0; 256]);
        let mut heap = Heap::new(&mut memory.0);
        let first = heap.allocate(3, 1).unwrap();
        let second = heap.allocate(64, 64).unwrap();
        assert_eq!(first.len(), 3);
        assert_eq!(second.as_ptr().addr() - first.as_ptr().addr(), 64);
        assert_eq!(heap.allocate(1, 1).unwrap().len(), 1);
        for (size, alignment) in [(128, 1), (65, 64), (usize::MAX, 1)] {
            assert!(heap.allocate(size, alignment).is_err());
        }
        // Nothing was lost.
        assert_eq!(heap.allocate(127, 1).unwrap().len(), 127);
        assert!(heap.allocate(0, 1).unwrap().is_empty());
    }
}
