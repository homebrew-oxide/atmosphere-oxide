// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Trees that map offsets to entries.
//!
//! The entries are sorted by their offset and fill nodes of a fixed size, the entry sets. The first
//! node of the node storage (L1) has the first offsets of all entry sets. If they do not fit, it has
//! the first offsets of further nodes (L2), which have the offsets of the entry sets. The space that
//! is left in L1 then has the offsets of the first entry sets.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use ams_fs::{Storage, SubStorage, try_arc};
use ams_os::Mutex;
use ams_results::{Error, Result, fs};
use bytemuck::{Pod, Zeroable};

use crate::PooledBuffer;

/// The header of a table in an archive.
#[doc(alias = "BucketTree::Header")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct BucketTreeHeader {
    pub magic: u32,
    pub version: u32,
    pub entry_count: i32,
    pub reserved: i32,
}

const _: () = assert!(size_of::<BucketTreeHeader>() == 0x10);

impl BucketTreeHeader {
    pub const MAGIC: u32 = u32::from_le_bytes(*b"BKTR");
    pub const VERSION: u32 = 1;

    #[doc(alias = "Format")]
    pub const fn new(entry_count: i32) -> Self {
        Self {
            magic: Self::MAGIC,
            version: Self::VERSION,
            entry_count,
            reserved: 0,
        }
    }

    pub fn verify(&self) -> Result {
        if self.magic != Self::MAGIC {
            return Err(fs::INVALID_BUCKET_TREE_SIGNATURE);
        }
        if self.entry_count < 0 {
            return Err(fs::INVALID_BUCKET_TREE_ENTRY_COUNT);
        }
        if self.version > Self::VERSION {
            return Err(fs::UNSUPPORTED_VERSION);
        }
        Ok(())
    }
}

/// The header of a node.
#[doc(alias = "BucketTree::NodeHeader")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NodeHeader {
    pub index: i32,
    pub count: i32,
    /// Where the range of the node ends.
    #[doc(alias = "offset")]
    pub end_offset: i64,
}

const NODE_HEADER_SIZE: usize = size_of::<NodeHeader>();
const _: () = assert!(NODE_HEADER_SIZE == 0x10);

impl NodeHeader {
    pub fn verify(&self, node_index: i64, node_size: usize, entry_size: usize) -> Result {
        if i64::from(self.index) != node_index {
            return Err(fs::INVALID_BUCKET_TREE_NODE_INDEX);
        }
        if entry_size == 0 || node_size < entry_size + NODE_HEADER_SIZE {
            return Err(fs::INVALID_SIZE);
        }
        let max_count = (node_size - NODE_HEADER_SIZE) / entry_size;
        if self.count <= 0 || self.count as usize > max_count {
            return Err(fs::INVALID_BUCKET_TREE_NODE_ENTRY_COUNT);
        }
        if self.end_offset < 0 {
            return Err(fs::INVALID_BUCKET_TREE_NODE_OFFSET);
        }
        Ok(())
    }
}

/// The range that a tree covers.
#[doc(alias = "BucketTree::Offsets")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offsets {
    pub start: i64,
    pub end: i64,
}

impl Offsets {
    #[doc(alias = "IsInclude")]
    pub const fn contains(&self, offset: i64) -> bool {
        self.start <= offset && offset < self.end
    }

    #[doc(alias = "IsInclude")]
    pub const fn contains_range(&self, offset: i64, size: i64) -> bool {
        size > 0 && self.start <= offset && size <= self.end.saturating_sub(offset)
    }
}

/// An entry of a [`BucketTree`]. It begins with its offset.
pub trait Entry: Pod + Send + Sync {
    /// Returns where the range of the entry starts. It ends where the next entry starts.
    #[doc(alias = "GetVirtualOffset")]
    fn virtual_offset(&self) -> i64;
}

/// An entry that tells where its data is.
///
/// Entries whose data is in another place can interrupt data that is otherwise continuous. If such a
/// fragment is small, one read of the whole range is faster than a read for every part of it.
pub trait ContinuousEntry: Entry {
    const FRAGMENT_SIZE_MAX: i64;

    #[doc(alias = "GetPhysicalOffset")]
    fn physical_offset(&self) -> i64;

    fn is_fragment(&self) -> bool;
}

/// What [`Visitor::scan_continuous_reading`] has found.
#[derive(Clone, Copy, Debug, Default)]
pub struct ContinuousReadingInfo {
    read_size: i64,
    skip_count: i32,
    is_done: bool,
}

impl ContinuousReadingInfo {
    /// Counts one entry, and returns whether the next scan is due.
    #[doc(alias = "CheckNeedScan")]
    pub fn needs_scan(&mut self) -> bool {
        self.skip_count -= 1;
        self.skip_count <= 0
    }

    /// Returns how much can be read at once, or nothing if that would not help.
    #[doc(alias("CanDo", "GetReadSize"))]
    pub fn read_size(&self) -> Option<i64> {
        (self.read_size > 0).then_some(self.read_size)
    }

    #[doc(alias = "Done")]
    pub fn set_done(&mut self) {
        self.read_size = 0;
        self.is_done = true;
    }

    /// Returns whether the data of all entries that are no fragments has been read.
    pub const fn is_done(&self) -> bool {
        self.is_done
    }
}

/// The first node, which stays in memory.
struct FirstNode {
    /// The header, and all offsets that fit into the node.
    words: Vec<i64>,
    count: usize,
    range: Offsets,
}

impl FirstNode {
    const HEADER_WORDS: usize = NODE_HEADER_SIZE / size_of::<i64>();

    fn offsets(&self) -> &[i64] {
        &self.words[Self::HEADER_WORDS..]
    }
}

/// A tree of entries of type `E`, which are in storages of type `S`.
#[doc(alias("OffsetCache", "Finalize"))]
pub struct BucketTree<E, S> {
    node_storage: S,
    entry_storage: S,
    node_size: usize,
    entry_set_count: i64,
    first_node: Mutex<Option<Arc<FirstNode>>>,
    entry: PhantomData<E>,
}

impl<E: Entry, S: Storage> BucketTree<E, S> {
    const ENTRY_SIZE: usize = size_of::<E>();

    pub const NODE_SIZE_MIN: usize = 1 << 10;
    pub const NODE_SIZE_MAX: usize = 512 << 10;

    /// Reads the first node.
    ///
    /// # Panics
    ///
    /// Panics if the size of a node is not a power of two between
    /// [`NODE_SIZE_MIN`](Self::NODE_SIZE_MIN) and [`NODE_SIZE_MAX`](Self::NODE_SIZE_MAX).
    #[doc(alias = "Initialize")]
    pub fn new(
        node_storage: S,
        entry_storage: S,
        node_size: usize,
        entry_count: i32,
    ) -> Result<Self> {
        Self::check_node_size(node_size);
        if entry_count <= 0 {
            return Err(fs::INVALID_ARGUMENT.into());
        }
        let tree = Self {
            node_storage,
            entry_storage,
            node_size,
            entry_set_count: Self::entry_set_count(node_size, entry_count),
            first_node: Mutex::new(None),
            entry: PhantomData,
        };
        tree.first_node()?;
        Ok(tree)
    }

    const fn check_node_size(node_size: usize) {
        assert!(node_size.is_power_of_two());
        assert!(Self::NODE_SIZE_MIN <= node_size && node_size <= Self::NODE_SIZE_MAX);
        assert!(Self::ENTRY_SIZE >= size_of::<i64>());
        assert!(node_size >= Self::ENTRY_SIZE + NODE_HEADER_SIZE);
    }

    #[doc(alias = "GetOffsetCount")]
    const fn offset_count(node_size: usize) -> i64 {
        ((node_size - NODE_HEADER_SIZE) / size_of::<i64>()) as i64
    }

    #[doc(alias = "GetEntrySetCount")]
    fn entry_set_count(node_size: usize, entry_count: i32) -> i64 {
        let entries_per_node = (node_size - NODE_HEADER_SIZE) / Self::ENTRY_SIZE;
        i64::from(
            entry_count
                .cast_unsigned()
                .div_ceil(entries_per_node as u32),
        )
    }

    /// Returns the size of the nodes with offsets for `entry_count` entries.
    ///
    /// # Panics
    ///
    /// Panics if the size of a node is wrong, or if two layers of nodes are not enough.
    #[doc(alias = "QueryNodeStorageSize")]
    pub fn node_storage_size(node_size: usize, entry_count: i32) -> i64 {
        Self::check_node_size(node_size);
        if entry_count <= 0 {
            return 0;
        }
        let offset_count = Self::offset_count(node_size) as u64;
        let entry_set_count = Self::entry_set_count(node_size, entry_count) as u64;
        let l2_count = if entry_set_count <= offset_count {
            0
        } else {
            let l2_count = entry_set_count.div_ceil(offset_count);
            assert!(l2_count <= offset_count);
            (entry_set_count - (offset_count - (l2_count - 1))).div_ceil(offset_count)
        };
        (1 + l2_count as i64) * node_size as i64
    }

    /// Returns the size of the entry sets for `entry_count` entries.
    ///
    /// # Panics
    ///
    /// Panics if the size of a node is wrong.
    #[doc(alias = "QueryEntryStorageSize")]
    pub fn entry_storage_size(node_size: usize, entry_count: i32) -> i64 {
        Self::check_node_size(node_size);
        if entry_count <= 0 {
            return 0;
        }
        Self::entry_set_count(node_size, entry_count) * node_size as i64
    }

    #[doc(alias = "GetOffsets")]
    pub fn offsets(&self) -> Result<Offsets> {
        Ok(self.first_node()?.range)
    }

    /// Returns the first node, and reads it if it is not in memory.
    #[doc(alias = "EnsureOffsetCache")]
    fn first_node(&self) -> Result<Arc<FirstNode>> {
        let mut first_node = self.first_node.lock();
        if let Some(node) = &*first_node {
            return Ok(node.clone());
        }
        let node = try_arc(self.read_first_node()?, fs::BUFFER_ALLOCATION_FAILED)?;
        *first_node = Some(node.clone());
        Ok(node)
    }

    fn read_first_node(&self) -> Result<FirstNode> {
        let word_count = self.node_size / size_of::<i64>();
        let mut words = Vec::new();
        words
            .try_reserve_exact(word_count)
            .map_err(|_| fs::BUFFER_ALLOCATION_FAILED)?;
        words.resize(word_count, 0i64);
        self.node_storage
            .read(0, bytemuck::cast_slice_mut(&mut words))?;

        let (header, offsets) = words.split_at(FirstNode::HEADER_WORDS);
        let header: NodeHeader = bytemuck::pod_read_unaligned(bytemuck::cast_slice(header));
        header.verify(0, self.node_size, size_of::<i64>())?;

        let count = header.count as usize;
        // The offsets of the first entry sets are behind the offsets of the nodes.
        let start = match self.has_l2() && count < offsets.len() {
            true => offsets[count],
            false => offsets[0],
        };
        let end = header.end_offset;
        if !(0..=offsets[0]).contains(&start) || start >= end {
            return Err(fs::INVALID_BUCKET_TREE_ENTRY_OFFSET);
        }
        Ok(FirstNode {
            words,
            count,
            range: Offsets { start, end },
        })
    }

    #[doc(alias = "IsExistL2")]
    fn has_l2(&self) -> bool {
        Self::offset_count(self.node_size) < self.entry_set_count
    }

    /// Finds the entry whose range has `virtual_offset`.
    pub fn find(&self, virtual_offset: i64) -> Result<Visitor<'_, E, S>> {
        if virtual_offset < 0 {
            return Err(fs::INVALID_OFFSET);
        }
        let first_node = self.first_node()?;
        let entry_set_index = self.find_entry_set(&first_node, virtual_offset)?;
        if !(0..self.entry_set_count).contains(&entry_set_index) {
            return Err(fs::INVALID_BUCKET_TREE_NODE_OFFSET);
        }
        self.find_entry(first_node.range, virtual_offset, entry_set_index)
    }

    fn find_entry_set(&self, first_node: &FirstNode, virtual_offset: i64) -> Result<i64> {
        if virtual_offset >= first_node.range.end {
            return Err(fs::OUT_OF_RANGE);
        }
        let find = |offsets: &[i64]| {
            let index = offsets.partition_point(|&offset| offset <= virtual_offset);
            index.checked_sub(1).ok_or(fs::OUT_OF_RANGE)
        };
        let (offsets, first_sets) = first_node.offsets().split_at(first_node.count);
        if self.has_l2() && !first_sets.is_empty() && virtual_offset < offsets[0] {
            return Ok(find(first_sets)? as i64);
        }
        let index = find(offsets)? as i64;
        if !self.has_l2() {
            return Ok(index);
        }

        let node = NodeReader::new(
            &self.node_storage,
            (index + 1) * self.node_size as i64,
            self.node_size,
        )?;
        let header: NodeHeader = node.read(0)?;
        header.verify(index, self.node_size, size_of::<i64>())?;
        let Some(offset_index) = node.find(size_of::<i64>(), header.count, virtual_offset)? else {
            return Err(match node.buffer {
                Some(_) => fs::INVALID_BUCKET_TREE_VIRTUAL_OFFSET,
                None => fs::OUT_OF_RANGE,
            });
        };
        let offset_count = Self::offset_count(self.node_size);
        Ok(first_sets.len() as i64 + offset_count * index + offset_index as i64)
    }

    fn find_entry(
        &self,
        offsets: Offsets,
        virtual_offset: i64,
        entry_set_index: i64,
    ) -> Result<Visitor<'_, E, S>> {
        let node = NodeReader::new(
            &self.entry_storage,
            entry_set_index * self.node_size as i64,
            self.node_size,
        )?;
        let entry_set: EntrySetHeader = node.read(0)?;
        let header = entry_set.header;
        header.verify(entry_set_index, self.node_size, Self::ENTRY_SIZE)?;
        let entry_index = node
            .find(Self::ENTRY_SIZE, header.count, virtual_offset)?
            .ok_or(fs::OUT_OF_RANGE)?;
        let entry = node.read(NODE_HEADER_SIZE + entry_index * Self::ENTRY_SIZE)?;
        Ok(Visitor {
            tree: self,
            offsets,
            entry,
            entry_index: entry_index as i32,
            entry_set,
        })
    }

    fn read_entry(&self, entry_set_index: i32, entry_index: i32) -> Result<E> {
        let mut entry = E::zeroed();
        let offset = i64::from(entry_set_index) * self.node_size as i64
            + NODE_HEADER_SIZE as i64
            + i64::from(entry_index) * Self::ENTRY_SIZE as i64;
        self.entry_storage
            .read(offset, bytemuck::bytes_of_mut(&mut entry))?;
        Ok(entry)
    }

    /// Finds the first entry of a range, and returns what the tree covers.
    ///
    /// An entry outside of the tree gives `invalid_entry_offset`.
    pub(crate) fn find_range(
        &self,
        offset: i64,
        size: i64,
        invalid_entry_offset: Error,
    ) -> Result<(Offsets, Visitor<'_, E, S>)> {
        let offsets = self.offsets()?;
        if !offsets.contains_range(offset, size) {
            return Err(fs::OUT_OF_RANGE);
        }
        let visitor = self.find(offset)?;
        if !offsets.contains(visitor.entry().virtual_offset()) {
            return Err(invalid_entry_offset);
        }
        Ok((offsets, visitor))
    }

    /// Copies the entries of a range to `output`, and returns how many there are.
    ///
    /// If the output is empty, this only counts them.
    pub(crate) fn entry_list(
        &self,
        output: &mut [E],
        offset: i64,
        size: i64,
        invalid_entry_offset: Error,
    ) -> Result<usize> {
        if size == 0 {
            return Ok(0);
        }
        let (_, mut visitor) = self.find_range(offset, size, invalid_entry_offset)?;
        let end_offset = offset + size;
        let mut count = 0;
        while visitor.entry().virtual_offset() < end_offset {
            if !output.is_empty() {
                let Some(entry) = output.get_mut(count) else {
                    break;
                };
                *entry = *visitor.entry();
            }
            count += 1;
            if !visitor.can_move_next() {
                break;
            }
            visitor.move_next()?;
        }
        Ok(count)
    }

    /// Forgets the first node, and what the storages have cached.
    pub fn invalidate_cache(&self) -> Result {
        self.node_storage.invalidate(0, i64::MAX)?;
        self.entry_storage.invalidate(0, i64::MAX)?;
        *self.first_node.lock() = None;
        Ok(())
    }
}

impl<E: Entry, S: Storage + Clone> BucketTree<E, SubStorage<S>> {
    /// Reads the first node of a table that begins with its header.
    #[doc(alias = "Initialize")]
    pub fn open(table: S, node_size: usize) -> Result<Self> {
        let mut header = BucketTreeHeader::zeroed();
        table.read(0, bytemuck::bytes_of_mut(&mut header))?;
        header.verify()?;

        let entry_count = header.entry_count;
        Self::check_node_size(node_size);
        let offset_count = Self::offset_count(node_size);
        if Self::entry_set_count(node_size, entry_count) > offset_count * offset_count {
            return Err(fs::INVALID_BUCKET_TREE_ENTRY_COUNT);
        }
        let node_offset = size_of::<BucketTreeHeader>() as i64;
        let node_size_total = Self::node_storage_size(node_size, entry_count);
        let entry_offset = node_offset + node_size_total;
        let entry_size_total = Self::entry_storage_size(node_size, entry_count);
        Self::new(
            SubStorage::new(table.clone(), node_offset, node_size_total),
            SubStorage::new(table, entry_offset, entry_size_total),
            node_size,
            entry_count,
        )
    }
}

impl<E, S> fmt::Debug for BucketTree<E, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BucketTree")
            .field("node_size", &self.node_size)
            .field("entry_set_count", &self.entry_set_count)
            .finish_non_exhaustive()
    }
}

/// One node of a storage. It is read at once if the pool has a buffer that is large enough.
#[doc(alias = "StorageNode")]
struct NodeReader<'a, S> {
    storage: &'a S,
    offset: i64,
    buffer: Option<PooledBuffer>,
}

impl<'a, S: Storage> NodeReader<'a, S> {
    fn new(storage: &'a S, offset: i64, node_size: usize) -> Result<Self> {
        let mut buffer = Some(PooledBuffer::new(node_size, 1)).filter(|it| it.len() >= node_size);
        if let Some(buffer) = &mut buffer {
            storage.read(offset, &mut buffer[..node_size])?;
        }
        Ok(Self {
            storage,
            offset,
            buffer,
        })
    }

    fn read<T: Pod>(&self, offset: usize) -> Result<T> {
        if let Some(buffer) = &self.buffer {
            let bytes = &buffer[offset..offset + size_of::<T>()];
            return Ok(bytemuck::pod_read_unaligned(bytes));
        }
        let mut value = T::zeroed();
        self.storage.read(
            self.offset + offset as i64,
            bytemuck::bytes_of_mut(&mut value),
        )?;
        Ok(value)
    }

    /// Returns the last of `count` entries that does not start behind `virtual_offset`.
    fn find(&self, stride: usize, count: i32, virtual_offset: i64) -> Result<Option<usize>> {
        let mut start = 0;
        let mut size = count as usize;
        while size > 0 {
            let half = size / 2;
            let offset: i64 = self.read(NODE_HEADER_SIZE + (start + half) * stride)?;
            if offset <= virtual_offset {
                start += half + 1;
                size -= half + 1;
            } else {
                size = half;
            }
        }
        Ok(start.checked_sub(1))
    }
}

/// The header of an entry set with the offset of its first entry.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct EntrySetHeader {
    header: NodeHeader,
    start_offset: i64,
}

/// A position in a [`BucketTree`].
///
/// It stays where it is when it cannot move.
#[doc(alias = "BucketTree::Visitor")]
pub struct Visitor<'a, E, S> {
    tree: &'a BucketTree<E, S>,
    offsets: Offsets,
    entry: E,
    entry_index: i32,
    entry_set: EntrySetHeader,
}

impl<E: Entry, S: Storage> Visitor<'_, E, S> {
    #[doc(alias = "Get")]
    pub const fn entry(&self) -> &E {
        &self.entry
    }

    pub fn can_move_next(&self) -> bool {
        self.entry_index + 1 < self.entry_set.header.count
            || i64::from(self.entry_set.header.index) + 1 < self.tree.entry_set_count
    }

    pub const fn can_move_previous(&self) -> bool {
        self.entry_index > 0 || self.entry_set.header.index > 0
    }

    fn read_entry_set(&self, index: i32) -> Result<EntrySetHeader> {
        let tree = self.tree;
        let mut entry_set = EntrySetHeader::zeroed();
        tree.entry_storage.read(
            i64::from(index) * tree.node_size as i64,
            bytemuck::bytes_of_mut(&mut entry_set),
        )?;
        entry_set
            .header
            .verify(i64::from(index), tree.node_size, size_of::<E>())?;
        if entry_set.start_offset >= entry_set.header.end_offset {
            return Err(fs::INVALID_BUCKET_TREE_ENTRY_SET_OFFSET);
        }
        Ok(entry_set)
    }

    pub fn move_next(&mut self) -> Result {
        if !self.can_move_next() {
            return Err(fs::OUT_OF_RANGE);
        }
        let mut entry_set = self.entry_set;
        let mut entry_index = self.entry_index + 1;
        if entry_index == entry_set.header.count {
            entry_set = self.read_entry_set(entry_set.header.index + 1)?;
            if entry_set.start_offset != self.entry_set.header.end_offset {
                return Err(fs::INVALID_BUCKET_TREE_ENTRY_SET_OFFSET);
            }
            entry_index = 0;
        }
        self.move_to(entry_set, entry_index)
    }

    pub fn move_previous(&mut self) -> Result {
        if !self.can_move_previous() {
            return Err(fs::OUT_OF_RANGE);
        }
        let mut entry_set = self.entry_set;
        let mut entry_index = self.entry_index;
        if entry_index == 0 {
            entry_set = self.read_entry_set(entry_set.header.index - 1)?;
            if entry_set.header.end_offset != self.entry_set.start_offset {
                return Err(fs::INVALID_BUCKET_TREE_ENTRY_SET_OFFSET);
            }
            entry_index = entry_set.header.count;
        }
        self.move_to(entry_set, entry_index - 1)
    }

    fn move_to(&mut self, entry_set: EntrySetHeader, entry_index: i32) -> Result {
        self.entry = self.tree.read_entry(entry_set.header.index, entry_index)?;
        self.entry_set = entry_set;
        self.entry_index = entry_index;
        Ok(())
    }

    /// Looks for data that can be read at once, from `offset` in the current entry on.
    pub fn scan_continuous_reading(&self, offset: i64, size: i64) -> Result<ContinuousReadingInfo>
    where
        E: ContinuousEntry,
    {
        let mut info = ContinuousReadingInfo::default();
        let mut entry = self.entry;
        if size == 0 || entry.is_fragment() {
            return Ok(info);
        }
        if entry.virtual_offset() > offset {
            return Err(fs::OUT_OF_RANGE);
        }

        let tree = self.tree;
        let entry_set = self.entry_set.header;
        let entry_set_offset = i64::from(entry_set.index) * tree.node_size as i64;
        if entry_set_offset + tree.node_size as i64 > tree.entry_storage.size()? {
            return Err(fs::INVALID_BUCKET_TREE_NODE_ENTRY_COUNT);
        }
        let node = NodeReader::new(&tree.entry_storage, entry_set_offset, tree.node_size)?;

        let end_offset = offset.saturating_add(size);
        let mut current_offset = offset;
        let mut physical_offset = entry.physical_offset();
        let mut merge_size = 0;
        let mut readable_size = 0;
        let mut is_merged = false;
        let mut entry_index = self.entry_index;
        while entry_index < entry_set.count && current_offset < end_offset {
            let entry_offset = entry.virtual_offset();
            if entry_offset > current_offset {
                return Err(fs::INVALID_INDIRECT_ENTRY_OFFSET);
            }
            let mut next_entry = E::zeroed();
            let next_entry_offset = if entry_index + 1 < entry_set.count {
                let next_index = entry_index as usize + 1;
                next_entry = node.read(NODE_HEADER_SIZE + next_index * size_of::<E>())?;
                if !self.offsets.contains(next_entry.virtual_offset()) {
                    return Err(fs::INVALID_INDIRECT_ENTRY_OFFSET);
                }
                next_entry.virtual_offset()
            } else {
                entry_set.end_offset
            };
            if current_offset >= next_entry_offset {
                return Err(fs::INVALID_INDIRECT_ENTRY_OFFSET);
            }

            let data_size = next_entry_offset - current_offset;
            let remaining_size = end_offset - current_offset;
            let read_size = data_size.min(remaining_size);
            if entry.is_fragment() {
                if E::FRAGMENT_SIZE_MAX <= read_size || remaining_size <= data_size {
                    break;
                }
                merge_size += read_size;
            } else {
                if physical_offset != entry.physical_offset() {
                    break;
                }
                readable_size += merge_size + read_size;
                is_merged |= merge_size > 0;
                merge_size = 0;
            }

            current_offset += read_size;
            // Damaged entries can have any offset.
            physical_offset =
                physical_offset.wrapping_add(next_entry_offset.wrapping_sub(entry_offset));
            entry = next_entry;
            entry_index += 1;
        }

        if is_merged {
            info.read_size = readable_size;
        }
        info.skip_count = entry_index - self.entry_index;
        Ok(info)
    }
}

impl<E: fmt::Debug, S> fmt::Debug for Visitor<'_, E, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Visitor")
            .field("entry", &self.entry)
            .field("entry_index", &self.entry_index)
            .field("entry_set", &self.entry_set)
            .finish_non_exhaustive()
    }
}
