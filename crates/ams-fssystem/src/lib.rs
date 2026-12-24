// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The storages that content archives consist of, and the buffers behind them.
//!
//! - [`NcaReader`] checks the header of an archive, and [`NcaFileSystemDriver`] opens its sections.
//!   The keys come from the caller, as a [`NcaCryptoConfiguration`]. [`SplNcaCrypto`] uses them with
//!   the secure platform services.
//! - The other storages are the layers of a section. Each one gets the storage below it.
//! - [`buffers`] has the buffer manager, which keeps caches until somebody needs their memory.
//! - [`BufferedStorage`] keeps blocks of another storage in such caches.
//! - [`PooledBuffer`] is memory for a short time, for transfers from and to devices.

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::sync::Arc;

mod add_counter;
mod aes_ctr;
mod aes_ctr_counter_extended;
mod aes_xts;
mod alignment_matching;
mod asynchronous_access;
mod block_cache;
mod block_cache_buffered;
mod bucket_tree;
mod buffered_storage;
pub mod buffers;
mod cipher;
mod compressed;
mod compression;
mod crypto_configuration;
mod hash;
mod hierarchical_integrity;
mod hierarchical_sha256;
mod indirect;
mod integrity_verification;
mod nca_file_system_driver;
mod nca_header;
mod nca_reader;
mod pooled_buffer;
mod read_only_block_cache;
mod sparse;
mod speed_emulation;
mod spl_crypto;
mod switch;
mod thread_priority;
mod util;

pub use add_counter::add_counter;
pub use aes_ctr::{AesCtrKey, AesCtrStorage, AesCtrStorageExternal, aes_ctr_iv};
pub use aes_ctr_counter_extended::*;
pub use aes_xts::{AesXtsStorage, SoftwareXts, XtsCipher, aes_xts_iv};
pub use alignment_matching::*;
pub use asynchronous_access::*;
pub use block_cache_buffered::*;
pub use bucket_tree::*;
pub use buffered_storage::BufferedStorage;
pub use cipher::AesKey;
pub use compressed::*;
pub use compression::*;
pub use crypto_configuration::*;
pub use hash::{HASH_SIZE, Hash, HashAlgorithm};
pub use hierarchical_integrity::*;
pub use hierarchical_sha256::*;
pub use indirect::*;
pub use integrity_verification::*;
pub use nca_file_system_driver::*;
pub use nca_header::*;
pub use nca_reader::*;
pub use pooled_buffer::*;
pub use read_only_block_cache::*;
pub use sparse::*;
pub use speed_emulation::{set_speed_emulation_mode, speed_emulation_mode};
pub use spl_crypto::*;
pub use switch::*;
pub use thread_priority::{AccessMode, ScopedThreadPriorityChanger};

/// A storage that several others use.
pub type SharedStorage = Arc<dyn ams_fs::Storage>;
