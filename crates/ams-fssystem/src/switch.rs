// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Storages that choose between two others.

use core::fmt;

use ams_fs::{OperationId, QueryRangeInfo, Storage};
use ams_results::{Result, fs};
use bytemuck::Zeroable;

use crate::util::check_query_output;

/// Two storages with the same content. A function chooses one for every access.
pub struct SwitchStorage<T, F, P> {
    on_true: T,
    on_false: F,
    predicate: P,
}

impl<T: Storage, F: Storage, P: Fn() -> bool + Send + Sync> SwitchStorage<T, F, P> {
    pub const fn new(on_true: T, on_false: F, predicate: P) -> Self {
        Self {
            on_true,
            on_false,
            predicate,
        }
    }

    #[doc(alias = "SelectStorage")]
    fn select(&self) -> &dyn Storage {
        match (self.predicate)() {
            true => &self.on_true,
            false => &self.on_false,
        }
    }
}

impl<T, F, P> fmt::Debug for SwitchStorage<T, F, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SwitchStorage").finish_non_exhaustive()
    }
}

impl<T: Storage, F: Storage, P: Fn() -> bool + Send + Sync> Storage for SwitchStorage<T, F, P> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        self.select().read(offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        self.select().write(offset, buffer)
    }

    fn flush(&self) -> Result {
        self.select().flush()
    }

    fn set_size(&self, size: i64) -> Result {
        self.select().set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.select().size()
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        match operation {
            OperationId::INVALIDATE => {
                self.on_true
                    .operate_range(output, operation, offset, size, input)?;
                self.on_false
                    .operate_range(output, operation, offset, size, input)
            }
            OperationId::QUERY_RANGE => self
                .select()
                .operate_range(output, operation, offset, size, input),
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_SWITCH_STORAGE),
        }
    }
}

/// A range of a [`RegionSwitchStorage`].
#[doc(alias = "RegionSwitchStorage::Region")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub offset: i64,
    pub size: i64,
}

/// A storage that has one region from one storage, and the rest from another one.
pub struct RegionSwitchStorage<I, O> {
    inside: I,
    outside: O,
    region: Region,
}

impl<I: Storage, O: Storage> RegionSwitchStorage<I, O> {
    /// # Panics
    ///
    /// Panics if the region has negative numbers or ends behind the largest offset.
    pub const fn new(inside: I, outside: O, region: Region) -> Self {
        assert!(region.offset >= 0 && region.size >= 0);
        assert!(region.offset.checked_add(region.size).is_some());
        Self {
            inside,
            outside,
            region,
        }
    }

    /// Returns the storage for `offset`, and how many of `size` bytes it has.
    #[doc(alias = "CheckRegions")]
    fn select(&self, offset: i64, size: i64) -> (&dyn Storage, i64) {
        let start = self.region.offset;
        let end = start + self.region.size;
        if offset < start {
            (&self.outside, size.min(start.saturating_sub(offset)))
        } else if offset < end {
            (&self.inside, size.min(end - offset))
        } else {
            (&self.outside, size)
        }
    }
}

impl<I, O> fmt::Debug for RegionSwitchStorage<I, O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegionSwitchStorage")
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

impl<I: Storage, O: Storage> Storage for RegionSwitchStorage<I, O> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        let mut offset = offset;
        let mut rest = buffer;
        while !rest.is_empty() {
            let (storage, size) = self.select(offset, rest.len() as i64);
            let part;
            (part, rest) = rest.split_at_mut(size as usize);
            storage.read(offset, part)?;
            offset = offset.wrapping_add(size);
        }
        Ok(())
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        let mut offset = offset;
        let mut rest = buffer;
        while !rest.is_empty() {
            let (storage, size) = self.select(offset, rest.len() as i64);
            let part;
            (part, rest) = rest.split_at(size as usize);
            storage.write(offset, part)?;
            offset = offset.wrapping_add(size);
        }
        Ok(())
    }

    fn flush(&self) -> Result {
        self.inside.flush()?;
        self.outside.flush()
    }

    fn set_size(&self, size: i64) -> Result {
        self.inside.set_size(size)?;
        self.outside.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.inside.size()
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        match operation {
            OperationId::INVALIDATE => {
                self.inside
                    .operate_range(output, operation, offset, size, input)?;
                self.outside
                    .operate_range(output, operation, offset, size, input)
            }
            OperationId::QUERY_RANGE => {
                check_query_output(output)?;
                let mut merged = QueryRangeInfo::zeroed();
                let mut offset = offset;
                let mut rest = size;
                while rest > 0 {
                    let (storage, size) = self.select(offset, rest);
                    merged.merge(&storage.query_range(offset, size)?);
                    offset = offset.wrapping_add(size);
                    rest -= size;
                }
                output.copy_from_slice(bytemuck::bytes_of(&merged));
                Ok(())
            }
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_REGION_SWITCH_STORAGE),
        }
    }
}
