// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory for the many small things that a build collects.
//!
//! A list that grows in one piece needs its old and its new memory at the same time. These lists
//! grow in pieces of a few pages, which never move and which fit into a fragmented heap.

use alloc::alloc::Allocator;
use alloc::vec::Vec;

use ams_results::{Result, fs};

use crate::heap::BuildHeap;

/// Creates a list with room for `count` elements.
pub fn try_vec<T, A: Allocator>(count: usize, heap: A) -> Result<Vec<T, A>> {
    let mut list = Vec::new_in(heap);
    list.try_reserve_exact(count)
        .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_NEW)?;
    Ok(list)
}

/// A list of records of the same size. An index is 32 bits.
pub struct Records<T> {
    pieces: Vec<Vec<T, BuildHeap>>,
    heap: BuildHeap,
}

impl<T: Copy> Records<T> {
    const PER_PIECE: usize = 1024;

    pub fn new(heap: &BuildHeap) -> Self {
        Self {
            pieces: Vec::new(),
            heap: heap.clone(),
        }
    }

    pub fn len(&self) -> u32 {
        self.pieces.last().map_or(0, |last| {
            ((self.pieces.len() - 1) * Self::PER_PIECE + last.len()) as u32
        })
    }

    pub fn push(&mut self, record: T) -> Result<u32> {
        let index = self.len();
        // The largest number marks the end of a list.
        if index == u32::MAX {
            return Err(fs::OUT_OF_RANGE);
        }
        if (index as usize).is_multiple_of(Self::PER_PIECE) {
            let piece = try_vec(Self::PER_PIECE, self.heap.clone())?;
            self.pieces
                .try_reserve(1)
                .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_NEW)?;
            self.pieces.push(piece);
        }
        if let Some(last) = self.pieces.last_mut() {
            last.push(record);
        }
        Ok(index)
    }

    pub fn get(&self, index: u32) -> T {
        let index = index as usize;
        self.pieces[index / Self::PER_PIECE][index % Self::PER_PIECE]
    }

    pub fn update(&mut self, index: u32, change: impl FnOnce(&mut T)) {
        let index = index as usize;
        change(&mut self.pieces[index / Self::PER_PIECE][index % Self::PER_PIECE]);
    }
}

/// Where a name is in [`Names`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Name(u32);

impl Name {
    /// The name of the root directory.
    pub const EMPTY: Self = Self(u32::MAX);
}

/// The names of files and directories.
pub struct Names {
    pieces: Vec<Vec<u8, BuildHeap>>,
    heap: BuildHeap,
}

impl Names {
    const PIECE_SIZE: usize = 0x4000;
    /// The bytes in front of a name with its length.
    const PREFIX_SIZE: usize = size_of::<u16>();
    pub const MAX_LENGTH: usize = ams_fs::path::ENTRY_NAME_LENGTH_MAX;

    pub fn new(heap: &BuildHeap) -> Self {
        Self {
            pieces: Vec::new(),
            heap: heap.clone(),
        }
    }

    /// Takes the memory for all further names from another heap.
    pub fn switch_heap(&mut self, heap: &BuildHeap) -> NamesEnd {
        let end = NamesEnd(self.pieces.len());
        if let Some(last) = self.pieces.last_mut() {
            last.shrink_to_fit();
        }
        self.heap = heap.clone();
        end
    }

    /// Forgets all names after a change of the heap. The others can stay for longer than the build.
    pub fn truncate(&mut self, end: NamesEnd) {
        self.heap = self.heap.lasting();
        self.pieces.truncate(end.0);
        self.pieces.shrink_to_fit();
    }

    pub fn push(&mut self, name: &[u8]) -> Result<Name> {
        if name.len() > Self::MAX_LENGTH {
            return Err(fs::TOO_LONG_PATH);
        }
        let size = Self::PREFIX_SIZE + name.len();
        // A piece without spare capacity is from the heap before the last change.
        let has_room =
            |piece: &Vec<u8, _>| piece.capacity().min(Self::PIECE_SIZE) - piece.len() >= size;
        if !self.pieces.last().is_some_and(has_room) {
            if self.pieces.len() >= (u32::MAX as usize) / Self::PIECE_SIZE {
                return Err(fs::OUT_OF_RANGE);
            }
            let piece = try_vec(Self::PIECE_SIZE, self.heap.clone())?;
            self.pieces
                .try_reserve(1)
                .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_NEW)?;
            self.pieces.push(piece);
        }
        let index = self.pieces.len() - 1;
        let piece = &mut self.pieces[index];
        let start = piece.len();
        piece.extend_from_slice(&(name.len() as u16).to_le_bytes());
        piece.extend_from_slice(name);
        Ok(Name((index * Self::PIECE_SIZE + start) as u32))
    }

    pub fn get(&self, name: Name) -> &[u8] {
        if name == Name::EMPTY {
            return &[];
        }
        let position = name.0 as usize;
        let bytes = &self.pieces[position / Self::PIECE_SIZE][position % Self::PIECE_SIZE..];
        let length = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
        &bytes[Self::PREFIX_SIZE..][..length]
    }
}

/// A place in [`Names`] where the heap changed.
#[derive(Clone, Copy, Debug)]
pub struct NamesEnd(usize);
