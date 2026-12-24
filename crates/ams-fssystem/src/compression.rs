// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How data in a [`CompressedStorage`](crate::compressed::CompressedStorage) can be compressed.

use ams_compression::lz4;
use ams_ncm_types::open_enums;
use ams_results::{Result, fs};

open_enums! {
    pub struct CompressionType(u8) {
        NONE = 0,
        /// The storage has no data, all bytes are zero.
        ZEROS = 1,
        /// Nothing supports this one.
        TYPE_2 = 2,
        LZ4 = 3,
        /// The first value without a meaning.
        UNKNOWN = 4,
    }
}

/// The offset of compressed data is a multiple of this.
#[doc(alias = "CompressionBlockAlignment")]
pub const COMPRESSION_BLOCK_ALIGNMENT: i64 = 0x10;

impl CompressionType {
    /// Returns whether the data must begin at a multiple of [`COMPRESSION_BLOCK_ALIGNMENT`], and can
    /// only be read as a whole.
    pub fn is_block_alignment_required(self) -> bool {
        !matches!(self, Self::NONE | Self::ZEROS)
    }

    pub fn is_data_storage_access_required(self) -> bool {
        self != Self::ZEROS
    }

    #[doc(alias = "IsRandomAccessible")]
    pub fn is_randomly_accessible(self) -> bool {
        self == Self::NONE
    }

    /// Decompresses data that fills the output exactly.
    ///
    /// Upstream takes the function as a part of its configuration, and the only one is this.
    #[doc(alias("GetNcaDecompressorFunction", "GetNcaCompressionConfiguration"))]
    #[doc(alias("NcaCompressionConfiguration", "DecompressLz4"))]
    pub(crate) fn decompress(self, output: &mut [u8], input: &[u8]) -> Result {
        if self != Self::LZ4 {
            return Err(fs::UNEXPECTED_IN_COMPRESSED_STORAGE_B);
        }
        match lz4::decompress(output, input) {
            Ok(size) if size == output.len() => Ok(()),
            _ => Err(fs::UNEXPECTED_IN_COMPRESSED_STORAGE_C),
        }
    }
}
