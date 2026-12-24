// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A storage that takes its ranges from two others. Patches replace parts of an archive with it.

use core::fmt;

use ams_fs::{OperationId, QueryRangeInfo, Storage};
use ams_results::{Result, fs};
use bytemuck::{Pod, Zeroable};

use crate::bucket_tree::{BucketTree, ContinuousEntry, ContinuousReadingInfo, Entry};
use crate::util::check_query_output;

/// Tells where a range of an [`IndirectStorage`] is.
#[doc(alias("IndirectStorage::Entry", "IndirectStorage::EntryData"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed(4))]
pub struct IndirectEntry {
    #[doc(alias = "virt_offset")]
    pub virtual_offset: i64,
    #[doc(alias = "phys_offset")]
    pub physical_offset: i64,
    /// 0 for the original data, 1 for the data of the patch.
    pub storage_index: i32,
}

const _: () = assert!(size_of::<IndirectEntry>() == 0x14);

impl IndirectEntry {
    /// Returns where a part of the data is, if all of it is inside of the storage.
    fn data_offset(&self, offset: i64, size: i64, storage_size: i64) -> Option<i64> {
        let start = self.physical_offset.checked_add(offset)?;
        let end = start.checked_add(size)?;
        (self.physical_offset >= 0 && end <= storage_size).then_some(start)
    }
}

impl Entry for IndirectEntry {
    fn virtual_offset(&self) -> i64 {
        self.virtual_offset
    }
}

impl ContinuousEntry for IndirectEntry {
    const FRAGMENT_SIZE_MAX: i64 = 4 << 10;

    fn physical_offset(&self) -> i64 {
        self.physical_offset
    }

    fn is_fragment(&self) -> bool {
        self.storage_index != 0
    }
}

/// A part of an access.
struct Piece<'a> {
    storage: &'a dyn Storage,
    /// Where the part is in the storage.
    offset: i64,
    /// Where the part begins in the range of the access.
    position: i64,
    size: i64,
}

/// A storage that has some ranges from the original data, and the others from a patch.
///
/// `T` is the storage of the table.
pub struct IndirectStorage<T, O, P> {
    table: BucketTree<IndirectEntry, T>,
    original: O,
    patch: P,
}

impl<T, O, P> IndirectStorage<T, O, P> {
    pub const NODE_SIZE: usize = 16 << 10;
}

impl<T: Storage, O: Storage, P: Storage> IndirectStorage<T, O, P> {
    #[doc(alias("Initialize", "SetStorage"))]
    pub const fn new(table: BucketTree<IndirectEntry, T>, original: O, patch: P) -> Self {
        Self {
            table,
            original,
            patch,
        }
    }

    /// Copies the entries of a range to `output`, and returns how many there are.
    ///
    /// If the output is empty, this only counts them.
    #[doc(alias = "GetEntryList")]
    pub fn entry_list(
        &self,
        output: &mut [IndirectEntry],
        offset: i64,
        size: i64,
    ) -> Result<usize> {
        self.table
            .entry_list(output, offset, size, fs::INVALID_INDIRECT_ENTRY_OFFSET)
    }

    fn storage(&self, index: i32) -> Result<&dyn Storage> {
        match index {
            0 => Ok(&self.original),
            1 => Ok(&self.patch),
            _ => Err(fs::INVALID_INDIRECT_ENTRY_STORAGE_INDEX),
        }
    }

    /// Calls a function for every part of a range.
    ///
    /// If `is_continuous` is set, the function can get original data together with small fragments of
    /// the patch in it. It gets the fragments again, from the patch.
    fn operate_per_entry(
        &self,
        offset: i64,
        size: i64,
        is_continuous: bool,
        mut operate: impl FnMut(Piece<'_>) -> Result,
    ) -> Result {
        if size == 0 {
            return Ok(());
        }
        let (offsets, mut visitor) =
            self.table
                .find_range(offset, size, fs::INVALID_INDIRECT_ENTRY_OFFSET)?;
        let end_offset = offset + size;
        let mut current_offset = offset;
        let mut continuous = ContinuousReadingInfo::default();
        while current_offset < end_offset {
            let entry = *visitor.entry();
            if entry.virtual_offset > current_offset {
                return Err(fs::INVALID_INDIRECT_ENTRY_OFFSET);
            }
            let storage = self.storage(entry.storage_index)?;
            let data_offset = current_offset - entry.virtual_offset;
            let remaining_size = end_offset - current_offset;

            if is_continuous {
                if continuous.needs_scan() {
                    continuous = visitor.scan_continuous_reading(current_offset, remaining_size)?;
                }
                if let Some(size) = continuous.read_size() {
                    if entry.storage_index != 0 {
                        return Err(fs::INVALID_INDIRECT_ENTRY_STORAGE_INDEX);
                    }
                    let storage_size = storage.size()?;
                    if !(0..=storage_size).contains(&{ entry.physical_offset }) {
                        return Err(fs::INVALID_INDIRECT_ENTRY_OFFSET);
                    }
                    let data = entry.data_offset(data_offset, size, storage_size);
                    operate(Piece {
                        storage,
                        offset: data.ok_or(fs::INVALID_INDIRECT_STORAGE_SIZE)?,
                        position: current_offset - offset,
                        size,
                    })?;
                    continuous.set_done();
                }
            }

            let next_offset = if visitor.can_move_next() {
                visitor.move_next()?;
                let next_offset = visitor.entry().virtual_offset;
                if !offsets.contains(next_offset) {
                    return Err(fs::INVALID_INDIRECT_ENTRY_OFFSET);
                }
                next_offset
            } else {
                offsets.end
            };
            if current_offset >= next_offset {
                return Err(fs::INVALID_INDIRECT_ENTRY_OFFSET);
            }

            let size = remaining_size.min(next_offset - current_offset);
            if !continuous.is_done() || entry.storage_index != 0 {
                let data = entry.data_offset(data_offset, size, storage.size()?);
                operate(Piece {
                    storage,
                    offset: data.ok_or(fs::INDIRECT_STORAGE_CORRUPTED)?,
                    position: current_offset - offset,
                    size,
                })?;
            }
            current_offset += size;
        }
        Ok(())
    }

    pub(crate) fn read_entries(
        &self,
        offset: i64,
        buffer: &mut [u8],
        is_continuous: bool,
    ) -> Result {
        self.operate_per_entry(offset, buffer.len() as i64, is_continuous, |piece| {
            let start = piece.position as usize;
            let output = &mut buffer[start..start + piece.size as usize];
            piece.storage.read(piece.offset, output)
        })
    }
}

impl<T, O, P> fmt::Debug for IndirectStorage<T, O, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IndirectStorage")
            .field("table", &self.table)
            .finish_non_exhaustive()
    }
}

impl<T: Storage, O: Storage, P: Storage> Storage for IndirectStorage<T, O, P> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        self.read_entries(offset, buffer, true)
    }

    fn write(&self, _offset: i64, _buffer: &[u8]) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_INDIRECT_STORAGE)
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_INDIRECT_STORAGE)
    }

    fn size(&self) -> Result<i64> {
        Ok(self.table.offsets()?.end)
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        _input: &[u8],
    ) -> Result {
        match operation {
            OperationId::INVALIDATE => {
                self.table.invalidate_cache()?;
                self.original.invalidate(0, i64::MAX)?;
                self.patch.invalidate(0, i64::MAX)
            }
            OperationId::QUERY_RANGE => {
                check_query_output(output)?;
                if size > 0 {
                    let mut merged = QueryRangeInfo::zeroed();
                    self.operate_per_entry(offset, size, false, |piece| {
                        merged.merge(&piece.storage.query_range(piece.offset, piece.size)?);
                        Ok(())
                    })?;
                    output.copy_from_slice(bytemuck::bytes_of(&merged));
                }
                Ok(())
            }
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_INDIRECT_STORAGE),
        }
    }
}
