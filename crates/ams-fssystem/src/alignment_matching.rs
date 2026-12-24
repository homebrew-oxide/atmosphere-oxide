// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Storages that turn any access into one with whole blocks.

use core::fmt;
use core::sync::atomic::{AtomicI64, Ordering::Relaxed};

use ams_fs::{OperationId, Storage, check_access_range, check_offset_and_size};
use ams_results::Result;

use crate::PooledBuffer;
use crate::util::{align_down, align_up};

/// A part of an access that is inside of one block.
struct Piece {
    /// The offset of the block.
    block: i64,
    /// Where the piece begins in the block.
    skip: usize,
    /// Where the piece is in the buffer.
    start: usize,
    end: usize,
}

/// An access, split into whole blocks in the middle and pieces of blocks around them.
struct Access {
    offset: i64,
    size: usize,
    alignment: i64,
    /// Where the whole blocks are in the buffer.
    core_start: usize,
    core_end: usize,
}

impl Access {
    fn new(offset: i64, size: usize, alignment: usize) -> Self {
        let alignment = alignment as i64;
        let core_start = (align_up(offset, alignment) - offset) as usize;
        let core_size = size.saturating_sub(core_start) as i64;
        let core_size = align_down(core_size, alignment) as usize;
        // Without a whole block all of it counts as the end.
        let core_start = if core_size > 0 { core_start } else { 0 };
        Self {
            offset,
            size,
            alignment,
            core_start,
            core_end: core_start + core_size,
        }
    }

    fn core(&self) -> Option<(i64, core::ops::Range<usize>)> {
        let range = self.core_start..self.core_end;
        (!range.is_empty()).then(|| (self.offset + self.core_start as i64, range))
    }

    /// Returns the pieces at the start and at the end.
    fn pieces(&self) -> impl Iterator<Item = Piece> {
        let mut start = 0;
        core::iter::from_fn(move || {
            if start == self.core_start {
                start = self.core_end;
            }
            if start == self.size {
                return None;
            }
            let offset = self.offset + start as i64;
            let block = align_down(offset, self.alignment);
            let rest = (block + self.alignment - offset) as usize;
            let end = self.size.min(start + rest);
            let piece = Piece {
                block,
                skip: (offset - block) as usize,
                start,
                end,
            };
            start = end;
            Some(piece)
        })
    }
}

/// Reads a range from a storage that needs aligned accesses. `work` has the size of a block.
#[doc(alias = "AlignmentMatchingStorageImpl::Read")]
fn read_aligned(base: &impl Storage, work: &mut [u8], offset: i64, buffer: &mut [u8]) -> Result {
    let access = Access::new(offset, buffer.len(), work.len());
    if let Some((offset, range)) = access.core() {
        base.read(offset, &mut buffer[range])?;
    }
    for piece in access.pieces() {
        base.read(piece.block, work)?;
        let target = &mut buffer[piece.start..piece.end];
        target.copy_from_slice(&work[piece.skip..][..target.len()]);
    }
    Ok(())
}

/// Writes a range to a storage that needs aligned accesses. `work` has the size of a block.
#[doc(alias = "AlignmentMatchingStorageImpl::Write")]
fn write_aligned(base: &impl Storage, work: &mut [u8], offset: i64, buffer: &[u8]) -> Result {
    let access = Access::new(offset, buffer.len(), work.len());
    if let Some((offset, range)) = access.core() {
        base.write(offset, &buffer[range])?;
    }
    for piece in access.pieces() {
        base.read(piece.block, work)?;
        let source = &buffer[piece.start..piece.end];
        work[piece.skip..][..source.len()].copy_from_slice(source);
        base.write(piece.block, work)?;
    }
    Ok(())
}

/// The storage below and its size, which is only asked for once.
struct Base<S> {
    storage: S,
    /// Negative if it is not known.
    size: AtomicI64,
}

impl<S: Storage> Base<S> {
    const fn new(storage: S) -> Self {
        Self {
            storage,
            size: AtomicI64::new(-1),
        }
    }

    fn size(&self) -> Result<i64> {
        let known = self.size.load(Relaxed);
        if known >= 0 {
            return Ok(known);
        }
        let size = self.storage.size()?;
        self.size.store(size, Relaxed);
        Ok(size)
    }

    fn set_size(&self, size: i64, alignment: usize) -> Result {
        let result = self.storage.set_size(align_up(size, alignment as i64));
        self.size.store(-1, Relaxed);
        result
    }

    fn check_access(&self, offset: i64, size: usize) -> Result {
        check_access_range(offset, size as i64, self.size()?)
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
        alignment: usize,
    ) -> Result {
        if operation == OperationId::INVALIDATE {
            return self.storage.invalidate(offset, size);
        }
        if size == 0 {
            return Ok(());
        }
        let base_size = self.size()?;
        check_offset_and_size(offset, size)?;
        let alignment = alignment as i64;
        let start = align_down(offset, alignment);
        let end = align_up((offset + size).min(base_size), alignment);
        self.storage
            .operate_range(output, operation, start, end - start, input)
    }
}

macro_rules! common_methods {
    () => {
        fn flush(&self) -> Result {
            self.base.storage.flush()
        }

        fn set_size(&self, size: i64) -> Result {
            self.base.set_size(size, self.alignment())
        }

        fn size(&self) -> Result<i64> {
            self.base.size()
        }

        fn operate_range(
            &self,
            output: &mut [u8],
            operation: OperationId,
            offset: i64,
            size: i64,
            input: &[u8],
        ) -> Result {
            let alignment = self.alignment();
            self.base
                .operate_range(output, operation, offset, size, input, alignment)
        }
    };
}

/// A storage for any offset and size on top of one that needs multiples of `ALIGNMENT`, a power of two
/// up to 512.
pub struct AlignmentMatchingStorage<S, const ALIGNMENT: usize> {
    base: Base<S>,
}

impl<S: Storage, const ALIGNMENT: usize> AlignmentMatchingStorage<S, ALIGNMENT> {
    pub const fn new(base: S) -> Self {
        const { assert!(ALIGNMENT.is_power_of_two() && ALIGNMENT <= 0x200) };
        Self {
            base: Base::new(base),
        }
    }

    const fn alignment(&self) -> usize {
        ALIGNMENT
    }
}

impl<S, const ALIGNMENT: usize> fmt::Debug for AlignmentMatchingStorage<S, ALIGNMENT> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AlignmentMatchingStorage")
            .field("alignment", &ALIGNMENT)
            .finish_non_exhaustive()
    }
}

impl<S: Storage, const ALIGNMENT: usize> Storage for AlignmentMatchingStorage<S, ALIGNMENT> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        self.base.check_access(offset, buffer.len())?;
        read_aligned(&self.base.storage, &mut [0; ALIGNMENT], offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        self.base.check_access(offset, buffer.len())?;
        write_aligned(&self.base.storage, &mut [0; ALIGNMENT], offset, buffer)
    }

    common_methods!();
}

macro_rules! pooled_storage {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        pub struct $name<S> {
            base: Base<S>,
            alignment: usize,
        }

        impl<S: Storage> $name<S> {
            /// # Panics
            ///
            /// Panics if `alignment` is not a power of two.
            pub const fn new(base: S, alignment: usize) -> Self {
                assert!(alignment.is_power_of_two());
                Self {
                    base: Base::new(base),
                    alignment,
                }
            }

            const fn alignment(&self) -> usize {
                self.alignment
            }
        }

        impl<S> fmt::Debug for $name<S> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name))
                    .field("alignment", &self.alignment)
                    .finish_non_exhaustive()
            }
        }
    };
}

pooled_storage!(
    /// Like [`AlignmentMatchingStorage`], for larger blocks that are only known when the program runs.
    AlignmentMatchingStoragePooledBuffer
);

impl<S: Storage> Storage for AlignmentMatchingStoragePooledBuffer<S> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        self.base.check_access(offset, buffer.len())?;
        let mut work = PooledBuffer::new_large(self.alignment, self.alignment);
        read_aligned(
            &self.base.storage,
            &mut work[..self.alignment],
            offset,
            buffer,
        )
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        self.base.check_access(offset, buffer.len())?;
        let mut work = PooledBuffer::new_large(self.alignment, self.alignment);
        write_aligned(
            &self.base.storage,
            &mut work[..self.alignment],
            offset,
            buffer,
        )
    }

    common_methods!();
}

pooled_storage!(
    /// Like [`AlignmentMatchingStoragePooledBuffer`], and reads a range at once if the pool has a buffer
    /// for it.
    AlignmentMatchingStorageInBulkRead
);

impl<S: Storage> Storage for AlignmentMatchingStorageInBulkRead<S> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        self.base.check_access(offset, buffer.len())?;
        let alignment = self.alignment as i64;
        let start = align_down(offset, alignment);
        let end = align_up(offset + buffer.len() as i64, alignment);
        let size = (end - start) as usize;
        if start == offset && size == buffer.len() {
            return self.base.storage.read(offset, buffer);
        }

        let ideal_size = if size <= PooledBuffer::MAX_SIZE {
            size
        } else {
            self.alignment
        };
        let mut work = PooledBuffer::new(ideal_size, self.alignment);
        if size <= work.len() {
            self.base.storage.read(start, &mut work[..size])?;
            let skip = (offset - start) as usize;
            buffer.copy_from_slice(&work[skip..skip + buffer.len()]);
            return Ok(());
        }
        work.shrink(self.alignment);
        read_aligned(
            &self.base.storage,
            &mut work[..self.alignment],
            offset,
            buffer,
        )
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        self.base.check_access(offset, buffer.len())?;
        let mut work = PooledBuffer::new(self.alignment, self.alignment);
        write_aligned(
            &self.base.storage,
            &mut work[..self.alignment],
            offset,
            buffer,
        )
    }

    common_methods!();
}
