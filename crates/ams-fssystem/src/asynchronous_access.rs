// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How to split accesses that happen in the background.

use ams_results::Result;

use crate::util::align_down;

/// Finds out where accesses to a storage should end.
#[doc(alias = "IAsynchronousAccessSplitter")]
pub trait AsynchronousAccessSplitter: Send + Sync {
    /// Returns where an access from `offset` on should end, so that it takes about `access_size` bytes
    /// of the storage below.
    fn query_appropriate_offset(
        &self,
        offset: i64,
        access_size: i64,
        alignment: i64,
    ) -> Result<i64>;
}

/// Splits accesses into parts of the same size.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultAsynchronousAccessSplitter;

impl DefaultAsynchronousAccessSplitter {
    /// Returns how many accesses a range needs. Upstream has this for no other storage.
    #[doc(alias = "QueryInvocationCount")]
    pub fn query_invocation_count(
        &self,
        start_offset: i64,
        end_offset: i64,
        access_size: i64,
        alignment: i64,
    ) -> i64 {
        let size = end_offset - align_down(start_offset, alignment);
        (size + access_size - 1) / access_size
    }
}

impl AsynchronousAccessSplitter for DefaultAsynchronousAccessSplitter {
    fn query_appropriate_offset(
        &self,
        offset: i64,
        access_size: i64,
        alignment: i64,
    ) -> Result<i64> {
        Ok(align_down(offset.saturating_add(access_size), alignment))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_splitter() {
        let splitter = DefaultAsynchronousAccessSplitter;
        let query = |offset, size| splitter.query_appropriate_offset(offset, size, 0x4000);
        assert_eq!(query(0x123, 0x1_0000), Ok(0x1_0000));
        assert_eq!(query(0x3FFF, 1), Ok(0x4000));
        assert_eq!(
            splitter.query_invocation_count(0x123, 0x1_0001, 0x4000, 0x4000),
            5
        );
    }
}
