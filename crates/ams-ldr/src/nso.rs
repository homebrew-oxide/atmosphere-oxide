// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use bytemuck::{Pod, Zeroable};

/// A part of a module with its own permissions.
#[doc(alias("Segment_Text", "Segment_Ro", "Segment_Rw"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Segment {
    Text,
    ReadOnly,
    ReadWrite,
}

impl Segment {
    #[doc(alias = "Segment_Count")]
    pub const COUNT: usize = 3;

    pub const ALL: [Self; Self::COUNT] = [Self::Text, Self::ReadOnly, Self::ReadWrite];
}

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct NsoFlags: u32 {
        #[doc(alias = "Flag_CompressedText")]
        const COMPRESSED_TEXT = 1 << 0;
        #[doc(alias = "Flag_CompressedRo")]
        const COMPRESSED_READ_ONLY = 1 << 1;
        #[doc(alias = "Flag_CompressedRw")]
        const COMPRESSED_READ_WRITE = 1 << 2;
        #[doc(alias = "Flag_CheckHashText")]
        const CHECK_HASH_TEXT = 1 << 3;
        #[doc(alias = "Flag_CheckHashRo")]
        const CHECK_HASH_READ_ONLY = 1 << 4;
        #[doc(alias = "Flag_CheckHashRw")]
        const CHECK_HASH_READ_WRITE = 1 << 5;
        /// The code is not readable, only executable.
        #[doc(alias = "Flag_PreventCodeReads")]
        const PREVENT_CODE_READS = 1 << 6;
        /// The compressed segments use Zstandard and not LZ4.
        #[doc(alias = "Flag_UseZbicCompression")]
        const USE_ZBIC_COMPRESSION = 1 << 7;
        const _ = !0;
    }
}

impl NsoFlags {
    pub const fn is_compressed(self, segment: Segment) -> bool {
        self.contains(Self::from_bits_retain(1 << segment as u32))
    }

    pub const fn checks_hash(self, segment: Segment) -> bool {
        self.contains(Self::from_bits_retain(1 << (3 + segment as u32)))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct SegmentInfo {
    pub file_offset: u32,
    pub destination_offset: u32,
    pub size: u32,
    /// Belongs to the segment only by its place. See [`NsoHeader::bss_size`].
    extra: u32,
}

impl SegmentInfo {
    pub const fn new(file_offset: u32, destination_offset: u32, size: u32) -> Self {
        Self {
            file_offset,
            destination_offset,
            size,
            extra: 0,
        }
    }
}

/// The header of a program module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NsoHeader {
    pub magic: [u8; 4],
    pub version: u32,
    reserved_08: u32,
    pub flags: NsoFlags,
    pub segments: [SegmentInfo; Segment::COUNT],
    pub module_id: [u8; 0x20],
    pub compressed_sizes: [u32; Segment::COUNT],
    reserved_6c: [u8; 0x34],
    pub segment_hashes: [[u8; 0x20]; Segment::COUNT],
}

impl NsoHeader {
    #[doc(alias = "Magic")]
    pub const MAGIC: [u8; 4] = *b"NSO0";

    pub const fn segment(&self, segment: Segment) -> &SegmentInfo {
        &self.segments[segment as usize]
    }

    /// Returns the size of the memory after the last segment that starts with zeros.
    pub const fn bss_size(&self) -> u32 {
        self.segments[Segment::ReadWrite as usize].extra
    }

    pub const fn set_bss_size(&mut self, size: u32) {
        self.segments[Segment::ReadWrite as usize].extra = size;
    }
}

const _: () = {
    assert!(size_of::<NsoHeader>() == 0x100);
    assert!(core::mem::offset_of!(NsoHeader, module_id) == 0x40);
    assert!(core::mem::offset_of!(NsoHeader, segment_hashes) == 0xA0);
};
