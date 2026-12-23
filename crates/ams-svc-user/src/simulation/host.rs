// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Mapping the same memory at several addresses of the host, which must be a Unix.

use core::ffi::{c_int, c_void};
use core::ptr::NonNull;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::format;
use std::fs::File;
use std::os::fd::AsRawFd;

unsafe extern "C" {
    fn mmap(
        address: *mut c_void,
        size: usize,
        protection: c_int,
        flags: c_int,
        file: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(address: *mut c_void, size: usize) -> c_int;
    safe fn getpagesize() -> c_int;
}

const PROT_NONE: c_int = 0;
const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const MAP_SHARED: c_int = 1;
const MAP_PRIVATE: c_int = 2;
const MAP_FIXED: c_int = 0x10;
const MAP_ANONYMOUS: c_int = match cfg!(target_vendor = "apple") {
    true => 0x1000,
    false => 0x20,
};

const NO_FILE: c_int = -1;

pub fn page_size() -> usize {
    getpagesize() as usize
}

/// Creates memory that can be mapped, as a file without a name.
pub fn create_memory(size: usize) -> File {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let count = COUNT.fetch_add(1, Relaxed);
    let name = format!("ams-svc-user-{}-{count}", std::process::id());
    let path = std::env::temp_dir().join(name);
    let mut options = File::options();
    let file = options.read(true).write(true).create_new(true).open(&path);
    let file = file.expect("the host has no temporary files");
    std::fs::remove_file(&path).expect("the file is new");
    file.set_len(size as u64).expect("the host has no space");
    file
}

/// A reserved part of the address space. Accesses outside of mappings crash.
pub struct AddressSpace(NonNull<u8>);

// SAFETY: It is only an address, and the methods that change it take `&mut self`.
unsafe impl Send for AddressSpace {}

impl AddressSpace {
    pub const SIZE: usize = 0x4000_0000;

    pub fn reserve() -> Self {
        let flags = MAP_PRIVATE | MAP_ANONYMOUS;
        // SAFETY: The host picks an unused address.
        let start = unsafe {
            let any = core::ptr::null_mut();
            mmap(any, Self::SIZE, PROT_NONE, flags, NO_FILE, 0)
        };
        assert_ne!(start.addr(), usize::MAX, "the host has no address space");
        Self(NonNull::new(start.cast()).expect("a new address"))
    }

    pub fn address(&self) -> usize {
        self.0.as_ptr().expose_provenance()
    }

    /// Replaces the pages of a range.
    fn replace(
        &mut self,
        address: usize,
        size: usize,
        protection: c_int,
        flags: c_int,
        file: c_int,
    ) {
        let size = size.next_multiple_of(page_size());
        let offset = address - self.address();
        assert!(address.is_multiple_of(page_size()) && offset + size <= Self::SIZE);
        let start = self.0.as_ptr().wrapping_add(offset).cast();
        // SAFETY: The range is in the reserved address space, which only this value manages. The
        // calls that lead here make sure that nothing uses the old pages.
        let result = unsafe { mmap(start, size, protection, flags | MAP_FIXED, file, 0) };
        assert_eq!(result.addr(), address, "the host cannot map memory");
    }

    /// Shows the memory from `create_memory` at an address, which must fit the pages of the host.
    pub fn map(&mut self, address: usize, size: usize, memory: &File, is_writable: bool) {
        let protection = match is_writable {
            true => PROT_READ | PROT_WRITE,
            false => PROT_READ,
        };
        self.replace(address, size, protection, MAP_SHARED, memory.as_raw_fd());
    }

    pub fn unmap(&mut self, address: usize, size: usize) {
        let flags = MAP_PRIVATE | MAP_ANONYMOUS;
        self.replace(address, size, PROT_NONE, flags, NO_FILE);
    }
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        // SAFETY: The simulation is over, so nothing uses its memory any more.
        unsafe { munmap(self.0.as_ptr().cast(), Self::SIZE) };
    }
}
