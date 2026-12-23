// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The format of page tables and how to walk through them.
//!
//! This has no access to memory of its own. [`TableMemory`] stands for it, so
//! everything that is built on this can run against tables in a test.

mod entry;
mod walk;

pub use entry::{
    Access, Attributes, BLOCKS_PER_CONTIGUOUS_BLOCK, BLOCKS_PER_TABLE, DisableMerge, Entry, Level,
    MemoryType, Shareability,
};
pub use walk::{Block, Cursor, PageTable, TableMemory};
