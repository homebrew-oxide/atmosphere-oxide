// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The entries of an AArch64 translation table with pages of 4 KiB.

use core::fmt;

use bitflags::bitflags;

use crate::address::{PAGE_SIZE, PhysicalAddress};

/// The number of neighbors that share one entry of the TLB when they are marked
/// as contiguous.
#[doc(alias = "BlocksPerContiguousBlock")]
pub const BLOCKS_PER_CONTIGUOUS_BLOCK: usize = 16;

#[doc(alias = "BlocksPerTable")]
pub const BLOCKS_PER_TABLE: usize = PAGE_SIZE / size_of::<Entry>();

/// A level of the translation table, from pages to blocks of 1 GiB.
#[doc(alias = "EntryLevel")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    L3,
    L2,
    L1,
}

impl Level {
    pub const COUNT: usize = 3;

    const PAGE_BITS: u32 = PAGE_SIZE.trailing_zeros();
    const INDEX_BITS: u32 = BLOCKS_PER_TABLE.trailing_zeros();

    const fn shift(self) -> u32 {
        Self::PAGE_BITS + Self::INDEX_BITS * self as u32
    }

    #[doc(alias = "GetBlockSize")]
    pub const fn block_size(self) -> usize {
        1 << self.shift()
    }

    pub const fn contiguous_block_size(self) -> usize {
        self.block_size() * BLOCKS_PER_CONTIGUOUS_BLOCK
    }

    /// Returns the index of an address in a table of this level.
    #[doc(alias = "GetLevelIndex")]
    pub const fn index_of(self, address: u64) -> usize {
        (address >> self.shift()) as usize % BLOCKS_PER_TABLE
    }

    /// Returns the level of the tables that contain a table of this one.
    pub const fn parent(self) -> Option<Self> {
        match self {
            Self::L3 => Some(Self::L2),
            Self::L2 => Some(Self::L1),
            Self::L1 => None,
        }
    }

    pub const fn child(self) -> Option<Self> {
        match self {
            Self::L3 => None,
            Self::L2 => Some(Self::L3),
            Self::L1 => Some(Self::L2),
        }
    }
}

/// Who can do what with a page.
#[doc(alias = "Permission")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u64)]
pub enum Access {
    KernelReadWriteExecute = 1 << 54,
    KernelReadExecute = 1 << 54 | 2 << 6,
    KernelRead = 1 << 53 | 1 << 54 | 2 << 6,
    KernelReadWrite = 1 << 53 | 1 << 54,
    UserReadExecute = 1 << 53 | 3 << 6,
    UserRead = 1 << 53 | 1 << 54 | 3 << 6,
    UserReadWrite = 1 << 53 | 1 << 54 | 1 << 6,
}

#[doc(alias = "Shareable")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u64)]
pub enum Shareability {
    None = 0 << 8,
    Outer = 2 << 8,
    Inner = 3 << 8,
}

/// An index into the attributes that `MAIR_EL1` contains.
#[doc(alias = "PageAttribute")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u64)]
pub enum MemoryType {
    /// Device memory, where the end of a write is also the end of its effect.
    DeviceStrict = 0 << 2,
    /// Device memory, where the bus can acknowledge a write early.
    Device = 1 << 2,
    Normal = 2 << 2,
    NormalNotCacheable = 3 << 2,
}

/// The properties of a block without its address and its neighbors.
#[doc(alias = "entry_template")]
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct Attributes(u64);

macro_rules! bits {
    ($($(#[$meta:meta])* $with:ident, $get:ident: $bit:literal $(= $not:tt)?;)+) => {$(
        $(#[$meta])*
        #[must_use]
        pub const fn $with(self, value: bool) -> Self {
            Self(with_bit(self.0, $bit, $($not)? value))
        }

        pub const fn $get(self) -> bool {
            $($not)? (self.0 & (1 << $bit) != 0)
        }
    )+};
}

const fn with_bit(bits: u64, bit: u32, value: bool) -> u64 {
    bits & !(1 << bit) | (value as u64) << bit
}

impl Attributes {
    const ACCESSED: u64 = 1 << 10;

    /// If `is_mapped` is `false`, the entry keeps the page but every access to it
    /// fails.
    pub const fn new(
        access: Access,
        memory_type: MemoryType,
        shareability: Shareability,
        is_mapped: bool,
    ) -> Self {
        Self(
            access as u64
                | Self::ACCESSED
                | memory_type as u64
                | shareability as u64
                | is_mapped as u64,
        )
    }

    bits! {
        with_mapped, is_mapped: 0;
        with_user_access, is_user_accessible: 6;
        with_read_only, is_read_only: 7;
        /// A global entry matches the address spaces of all processes.
        with_global, is_global: 11 = !;
        with_privileged_execute_never, is_privileged_execute_never: 53;
        with_user_execute_never, is_user_execute_never: 54;
    }

    #[must_use]
    pub const fn with_shareability(self, shareability: Shareability) -> Self {
        Self(self.0 & !(3 << 8) | shareability as u64)
    }

    #[must_use]
    pub const fn with_memory_type(self, memory_type: MemoryType) -> Self {
        Self(self.0 & !(7 << 2) | memory_type as u64)
    }
}

impl fmt::Debug for Attributes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Attributes({:#x})", self.0)
    }
}

bitflags! {
    /// Which neighbors a block must stay separate from. The MMU ignores this.
    #[doc(alias = "SoftwareReservedBit")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct DisableMerge: u8 {
        /// The block is the first one of something.
        const HEAD = 1 << 0;
        /// The block is the first one of something, and none of the parts that
        /// it is split into can be merged into a block at another place.
        const HEAD_AND_BODY = 1 << 1;
        /// The block is the last one of something.
        const TAIL = 1 << 2;
    }
}

impl DisableMerge {
    const ANY_HEAD: Self = Self::HEAD.union(Self::HEAD_AND_BODY);
}

/// An entry of a translation table.
///
/// The kernel marks blocks with a bit of its own, so it can tell a block that is
/// not mapped from an empty entry. The entry of a table counts the entries that
/// are in use in that table, in bits that the MMU ignores.
#[doc(alias = "PageTableEntry")]
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct Entry(u64);

impl Entry {
    #[doc(alias = "InvalidPageTableEntry")]
    pub const EMPTY: Self = Self(0);

    const MAPPED: u64 = 1 << 0;
    const TABLE_OR_PAGE: u64 = 1 << 1;
    const CONTIGUOUS: u64 = 1 << 52;
    const DISABLE_MERGE_SHIFT: u32 = 55;
    const DISABLE_MERGE: u64 = (DisableMerge::all().bits() as u64) << Self::DISABLE_MERGE_SHIFT;
    #[doc(alias = "ExtensionFlag_Valid")]
    const BLOCK: u64 = 1 << 58;
    #[doc(alias = "ExtensionFlag_TestTableMask")]
    const KIND: u64 = Self::BLOCK | Self::TABLE_OR_PAGE;

    const ADDRESS: u64 = 0x0000_FFFF_FFFF_F000;
    const ATTRIBUTES: u64 = !(Self::ADDRESS | Self::CONTIGUOUS | Self::KIND | Self::DISABLE_MERGE);

    const REFERENCES_SHIFT: u32 = 2;
    const REFERENCES: u64 = 0x3FF << Self::REFERENCES_SHIFT;

    /// Creates the entry for a table with `references` entries in use.
    pub const fn table(
        table: PhysicalAddress,
        is_kernel: bool,
        privileged_execute_never: bool,
        references: usize,
    ) -> Self {
        // Processes can neither execute nor access what a table of the kernel maps.
        let limits = if is_kernel { 3 << 60 } else { 0 };
        Self(
            limits
                | (privileged_execute_never as u64) << 59
                | table.get()
                | (references as u64) << Self::REFERENCES_SHIFT
                | Self::TABLE_OR_PAGE
                | Self::MAPPED,
        )
    }

    pub const fn block(
        address: PhysicalAddress,
        level: Level,
        attributes: Attributes,
        disable_merge: DisableMerge,
        is_contiguous: bool,
    ) -> Self {
        let kind = match level {
            Level::L3 => Self::KIND,
            Level::L2 | Level::L1 => Self::BLOCK,
        };
        Self(
            attributes.0
                | (disable_merge.bits() as u64) << Self::DISABLE_MERGE_SHIFT
                | (is_contiguous as u64) << 52
                | address.get()
                | kind,
        )
    }

    /// Takes an entry from its raw form, for tables that something else has made.
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    #[doc(alias = "GetRawAttributesUnsafe")]
    pub const fn to_raw(self) -> u64 {
        self.0
    }

    /// Returns whether this is a block of a level, mapped or not.
    #[doc(alias = "IsPage")]
    pub const fn is_block(self, level: Level) -> bool {
        let kind = match level {
            Level::L3 => Self::KIND,
            Level::L2 | Level::L1 => Self::BLOCK,
        };
        self.0 & Self::KIND == kind
    }

    /// Returns whether the MMU continues with a table here. This is only for the
    /// levels above pages.
    #[doc(alias = "IsMappedTable")]
    pub const fn is_mapped_table(self) -> bool {
        self.0 & 3 == Self::TABLE_OR_PAGE | Self::MAPPED
    }

    /// Returns whether the MMU uses this entry.
    pub const fn is_mapped(self) -> bool {
        self.0 & Self::MAPPED != 0
    }

    pub const fn is_contiguous(self) -> bool {
        self.0 & Self::CONTIGUOUS != 0
    }

    pub const fn is_non_secure(self) -> bool {
        self.0 & 1 << 5 != 0
    }

    #[doc(alias = "GetSoftwareReservedBits")]
    pub const fn disable_merge(self) -> DisableMerge {
        DisableMerge::from_bits_truncate((self.0 >> Self::DISABLE_MERGE_SHIFT) as u8)
    }

    #[must_use]
    pub(super) const fn without_disable_merge(self) -> Self {
        Self(self.0 & !Self::DISABLE_MERGE)
    }

    #[doc(alias = "GetEntryTemplateForMerge")]
    pub const fn attributes(self) -> Attributes {
        Attributes(self.0 & Self::ATTRIBUTES)
    }

    /// Returns the address of the table that this entry refers to.
    #[doc(alias = "GetTable")]
    pub const fn table_address(self) -> PhysicalAddress {
        PhysicalAddress::new(self.0 & Self::ADDRESS)
    }

    /// Returns the address of the block that this entry refers to.
    #[doc(alias = "GetBlock")]
    pub const fn block_address(self, level: Level) -> PhysicalAddress {
        self.table_address().align_down(level.block_size())
    }

    #[doc(alias = "GetTableReferenceCount")]
    pub const fn table_references(self) -> usize {
        ((self.0 & Self::REFERENCES) >> Self::REFERENCES_SHIFT) as usize
    }

    #[doc(alias = "SetTableReferenceCount")]
    #[must_use]
    pub const fn with_table_references(self, count: usize) -> Self {
        // A table of the kernel has one reference more than entries.
        assert!(count <= BLOCKS_PER_TABLE + 1);
        Self(self.0 & !Self::REFERENCES | (count as u64) << Self::REFERENCES_SHIFT)
    }

    /// Marks an entry that something else has made as a block of the kernel.
    #[doc(alias = "SetValid")]
    #[must_use]
    pub(super) const fn with_block_mark(self) -> Self {
        assert!(self.0 & Self::BLOCK == 0);
        Self(self.0 | Self::BLOCK)
    }

    /// Returns the entry that maps part `index` of this block of the parent of
    /// `level`.
    #[doc(alias = "GetEntryTemplateForSeparate")]
    pub(super) fn separate(self, index: usize, level: Level) -> Self {
        let parent = level.parent().expect("no block is larger");
        let kept = match index {
            0 => DisableMerge::ANY_HEAD,
            1..BLOCKS_PER_CONTIGUOUS_BLOCK => DisableMerge::HEAD_AND_BODY,
            _ if index < BLOCKS_PER_TABLE - 1 => DisableMerge::empty(),
            _ => DisableMerge::TAIL,
        };
        Self::block(
            self.block_address(parent) + index * level.block_size(),
            level,
            self.attributes(),
            self.disable_merge() & kept,
            true,
        )
    }

    /// Returns entry `index` of a contiguous block that starts with this one,
    /// when its parts are not contiguous anymore.
    #[doc(alias = "GetEntryTemplateForSeparateContiguous")]
    pub(super) fn separate_contiguous(self, index: usize, level: Level) -> Self {
        let kept = match index {
            0 => DisableMerge::ANY_HEAD,
            _ if index < BLOCKS_PER_CONTIGUOUS_BLOCK - 1 => DisableMerge::empty(),
            _ => DisableMerge::TAIL,
        };
        Self::block(
            self.block_address(level) + index * level.block_size(),
            level,
            self.attributes(),
            self.disable_merge() & kept,
            false,
        )
    }
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Entry({:#x})", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATTRIBUTES: Attributes = Attributes::new(
        Access::UserReadWrite,
        MemoryType::Normal,
        Shareability::Inner,
        true,
    );

    #[test]
    fn entries_have_the_bits_of_the_mmu() {
        let page = Entry::block(
            PhysicalAddress::new(0x8000_1000),
            Level::L3,
            ATTRIBUTES.with_global(false),
            DisableMerge::HEAD,
            false,
        );
        assert_eq!(page.to_raw(), 0x04E0_0000_8000_1F4B);
        assert!(page.is_block(Level::L3) && !page.is_block(Level::L2));
        assert_eq!(page.attributes(), ATTRIBUTES.with_global(false));

        let block = Entry::block(
            PhysicalAddress::new(0x8020_0000),
            Level::L2,
            ATTRIBUTES.with_mapped(false),
            DisableMerge::empty(),
            true,
        );
        assert_eq!(block.to_raw(), 0x0470_0000_8020_0748);
        assert!(block.is_block(Level::L2) && !block.is_mapped() && block.is_contiguous());

        let table = Entry::table(PhysicalAddress::new(0x9000_0000), true, true, 3);
        assert_eq!(table.to_raw(), 0x3800_0000_9000_000F);
        assert!(table.is_mapped_table() && !table.is_block(Level::L2));
        assert_eq!(table.with_table_references(513).table_references(), 513);
        assert_eq!(table.table_address(), PhysicalAddress::new(0x9000_0000));
    }

    #[test]
    fn attributes_change_one_by_one() {
        let changed = ATTRIBUTES
            .with_read_only(true)
            .with_memory_type(MemoryType::Device)
            .with_shareability(Shareability::Outer)
            .with_privileged_execute_never(false);
        assert_eq!(ATTRIBUTES.0 ^ changed.0, 1 << 7 | 3 << 2 | 1 << 8 | 1 << 53);
        assert!(changed.is_read_only() && ATTRIBUTES.is_global());
    }
}
