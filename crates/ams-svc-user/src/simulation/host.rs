// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Mapping the same memory at several addresses of the host, which must be a Unix.

use core::ffi::{c_int, c_void};
use core::ops::Range;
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

/// A reserved part of the address space. The host only backs the pages that are used.
pub struct AddressSpace {
    /// The whole reservation, which is larger because of the alignment.
    reserved: NonNull<c_void>,
    reserved_size: usize,
    start: NonNull<u8>,
    size: usize,
}

// SAFETY: It is only an address, and the methods that change it take `&mut self`.
unsafe impl Send for AddressSpace {}

impl AddressSpace {
    /// Reserves addresses without memory. Accesses outside of mappings crash.
    pub fn without_memory(size: usize, align: usize) -> Self {
        Self::reserve(size, align, PROT_NONE)
    }

    /// Reserves addresses with zeroed memory.
    pub fn with_memory(size: usize, align: usize) -> Self {
        Self::reserve(size, align, PROT_READ | PROT_WRITE)
    }

    fn reserve(size: usize, align: usize, protection: c_int) -> Self {
        let flags = MAP_PRIVATE | MAP_ANONYMOUS;
        let reserved_size = size + align;
        // SAFETY: The host picks an unused address.
        let reserved = unsafe {
            let any = core::ptr::null_mut();
            mmap(any, reserved_size, protection, flags, NO_FILE, 0)
        };
        assert_ne!(reserved.addr(), usize::MAX, "the host has no address space");
        let start = reserved.map_addr(|address| address.next_multiple_of(align));
        Self {
            reserved: NonNull::new(reserved).expect("a new address"),
            reserved_size,
            start: NonNull::new(start.cast()).expect("a new address"),
            size,
        }
    }

    pub fn start(&self) -> *mut u8 {
        self.start.as_ptr()
    }

    pub fn region(&self) -> Range<usize> {
        let start = self.start().expose_provenance();
        start..start + self.size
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
        let offset = address - self.region().start;
        assert!(address.is_multiple_of(page_size()) && offset + size <= self.size);
        let start = self.start().wrapping_add(offset).cast();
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
        unsafe { munmap(self.reserved.as_ptr(), self.reserved_size) };
    }
}
