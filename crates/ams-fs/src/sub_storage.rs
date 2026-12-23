// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::sync::atomic::{AtomicI64, Ordering};

use ams_results::{Result, fs};

use crate::{OperationId, Storage, check_access_range, check_offset_and_size};

/// A range of another storage.
///
/// The storage below can be a reference, an [`Arc`](alloc::sync::Arc) or a storage of its own.
/// Upstream also has a sub storage without a storage below, which is an `Option` here.
pub struct SubStorage<S> {
    base: S,
    offset: i64,
    size: AtomicI64,
    is_resizable: bool,
}

impl<S: Storage> SubStorage<S> {
    /// # Panics
    ///
    /// Panics if `offset` or `size` is negative.
    pub const fn new(base: S, offset: i64, size: i64) -> Self {
        assert!(offset >= 0 && size >= 0, "the range is negative");
        Self {
            base,
            offset,
            size: AtomicI64::new(size),
            is_resizable: false,
        }
    }

    /// Makes a storage for a range of this one that uses the storage below directly.
    ///
    /// # Panics
    ///
    /// Panics if the range is not inside of this storage.
    pub fn sub_storage(&self, offset: i64, size: i64) -> Self
    where
        S: Clone,
    {
        let end = offset.checked_add(size);
        assert!(
            end.is_some_and(|end| end <= self.current_size()),
            "the range is outside of the storage"
        );
        Self::new(self.base.clone(), offset + self.offset, size)
    }

    /// Allows to change the size when the range is at the end of the storage below.
    #[doc(alias = "SetResizable")]
    pub const fn resizable(mut self) -> Self {
        self.is_resizable = true;
        self
    }

    fn current_size(&self) -> i64 {
        self.size.load(Ordering::Relaxed)
    }
}

impl<S: Clone> Clone for SubStorage<S> {
    fn clone(&self) -> Self {
        Self {
            base: self.base.clone(),
            offset: self.offset,
            size: AtomicI64::new(self.size.load(Ordering::Relaxed)),
            is_resizable: self.is_resizable,
        }
    }
}

impl<S> fmt::Debug for SubStorage<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubStorage")
            .field("offset", &self.offset)
            .field("size", &self.size)
            .field("is_resizable", &self.is_resizable)
            .finish_non_exhaustive()
    }
}

impl<S: Storage> Storage for SubStorage<S> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        check_access_range(offset, buffer.len() as i64, self.current_size())?;
        self.base.read(self.offset + offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        check_access_range(offset, buffer.len() as i64, self.current_size())?;
        self.base.write(self.offset + offset, buffer)
    }

    fn flush(&self) -> Result {
        self.base.flush()
    }

    fn set_size(&self, size: i64) -> Result {
        if !self.is_resizable {
            return Err(fs::UNSUPPORTED_SET_SIZE_FOR_NOT_RESIZABLE_SUB_STORAGE);
        }
        check_offset_and_size(self.offset, size)?;
        if self.base.size()? != self.offset + self.current_size() {
            return Err(fs::UNSUPPORTED_SET_SIZE_FOR_RESIZABLE_SUB_STORAGE);
        }

        self.base.set_size(self.offset + size)?;
        self.size.store(size, Ordering::Relaxed);
        Ok(())
    }

    fn size(&self) -> Result<i64> {
        Ok(self.current_size())
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        if operation != OperationId::INVALIDATE {
            if size == 0 {
                return Ok(());
            }
            check_offset_and_size(offset, size)?;
        }
        // Invalidation takes any offset, also one that wraps around.
        let offset = self.offset.wrapping_add(offset);
        self.base
            .operate_range(output, operation, offset, size, input)
    }
}
