// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fs::try_arc;
use ams_fssystem::buffers::FileSystemBufferManager;
use ams_fssystem::{NcaKeys, SplNcaCrypto, initialize_buffer_pool};
use ams_mem::StaticMemory;
use ams_results::{Result, fs};
use ams_spl::{Fs, Spl};

use crate::StorageOnNcaCreator;
use crate::access_control::set_debug_flag_enabled;

/// The service of the system has 6 MiB, because it does more.
const BUFFER_POOL_SIZE: usize = 1 << 20;
/// The service of the system has 14 MiB.
const BUFFER_MANAGER_HEAP_SIZE: usize = 1 << 20;
const MAX_CACHE_COUNT: usize = 1024;
const BLOCK_SIZE: usize = 16 << 10;

#[repr(C, align(0x1000))]
struct PageAligned<const SIZE: usize>(StaticMemory<SIZE>);

static BUFFER_POOL: PageAligned<BUFFER_POOL_SIZE> = PageAligned(StaticMemory::new());
static BUFFER_MANAGER_HEAP: PageAligned<BUFFER_MANAGER_HEAP_SIZE> =
    PageAligned(StaticMemory::new());

/// Prepares a program to open file systems in the way the services do.
///
/// It gives memory to the buffers, and stops errors of `ams_fs_client` from ending the program. The
/// result opens content archives with the keys of the console, which come from `keys`.
///
/// # Panics
///
/// Panics if somebody calls it twice.
#[doc(alias("InitializeForAtmosphereMitm", "InitializeForFileSystemProxy"))]
pub fn initialize_library(spl: &'static Spl<Fs>, keys: &NcaKeys) -> Result<StorageOnNcaCreator> {
    set_debug_flag_enabled(spl.is_development_function_enabled());

    let crypto = try_arc(
        SplNcaCrypto::new(spl, keys)?,
        fs::ALLOCATION_MEMORY_FAILED_NEW,
    )?;
    let buffer_manager = try_arc(
        FileSystemBufferManager::new(
            MAX_CACHE_COUNT,
            BUFFER_MANAGER_HEAP.0.take(),
            BLOCK_SIZE,
            None,
        )?,
        fs::ALLOCATION_MEMORY_FAILED_NEW,
    )?;
    initialize_buffer_pool(BUFFER_POOL.0.take())?;
    ams_fs_client::set_enabled_auto_abort(false);

    let configuration = keys.configuration(crypto, spl.is_development());
    Ok(StorageOnNcaCreator::new(configuration, buffer_manager))
}
