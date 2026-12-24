// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory that the kernel reaches at a fixed distance from its physical
//! address.
//!
//! Processes, devices and the MMU use this memory at the same time as the kernel.
//! So nothing in it is ever a value of Rust. The kernel reads and writes it in
//! whole words, atomically or with instructions of its own, and all of its data
//! structures there are made of such words. That is why [`LinearMap`] is safe to
//! use with any address: a wrong one can damage data, but not break a rule of the
//! language.

use core::fmt;
use core::ops::Range;
use core::slice;
use core::sync::atomic::{AtomicU16, AtomicU32, AtomicU64};

use ams_kern_arch::user::{self, Access};
use ams_kern_base::cache;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress, VirtualAddress};
use ams_svc::ThreadLocalRegion;

/// Access to physical memory.
#[doc(alias = "GetLinearMappedVirtualAddress")]
pub struct LinearMap {
    start: PhysicalAddress,
    size: usize,
    memory: *mut u8,
}

// SAFETY: All accesses are atomic, or done by instructions that Rust does not see.
unsafe impl Send for LinearMap {}
// SAFETY: As above.
unsafe impl Sync for LinearMap {}

impl LinearMap {
    /// Describes `size` bytes at the physical address `start`, which are mapped at
    /// `memory`.
    ///
    /// # Safety
    ///
    /// The memory must stay mapped as normal memory that can be read and written.
    /// No reference of Rust may ever point into it, except to atomic values. The
    /// owner of a page can make an exception for its own page, as long as nobody
    /// else gets the address.
    ///
    /// # Panics
    ///
    /// Panics if something is not aligned to pages.
    pub const unsafe fn new(start: PhysicalAddress, memory: *mut u8, size: usize) -> Self {
        assert!(start.is_aligned(PAGE_SIZE) && size.is_multiple_of(PAGE_SIZE));
        Self {
            start,
            size,
            memory,
        }
    }

    /// Creates memory for tests, which is zero at first and never freed.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn simulated(start: PhysicalAddress, size: usize) -> Self {
        assert!(size != 0);
        // An allocation with this alignment would be filled at once. Without it, the
        // host only gives the pages that a test uses.
        let layout = std::alloc::Layout::array::<u8>(size + PAGE_SIZE).expect("the size fits");
        // SAFETY: The size is not zero.
        let memory = unsafe { std::alloc::alloc_zeroed(layout) };
        assert!(!memory.is_null(), "there is not enough memory");
        // SAFETY: The offset is less than a page.
        let memory = unsafe { memory.add(memory.align_offset(PAGE_SIZE)) };
        // SAFETY: Nobody else has the address, and the memory is never freed.
        unsafe { Self::new(start, memory, size) }
    }

    /// Returns the bytes of a page.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn simulated_page(&self, page: PhysicalAddress) -> &ams_kern_arch::user::simulated::Page {
        let bytes = self.pointer(page, PAGE_SIZE);
        // SAFETY: The pointer is valid, and all accesses are atomic.
        unsafe { &*bytes.cast() }
    }

    pub const fn start(&self) -> PhysicalAddress {
        self.start
    }

    pub const fn size(&self) -> usize {
        self.size
    }

    /// Returns whether a range is completely in this memory.
    #[inline(always)]
    pub fn contains(&self, address: PhysicalAddress, size: usize) -> bool {
        // The distance is too large if the address is before the start.
        let offset = address - self.start;
        offset <= self.size && size <= self.size - offset
    }

    // Every access to an entry of a page table goes through this, and a build for
    // the size would call it.
    #[inline(always)]
    #[track_caller]
    fn pointer(&self, address: PhysicalAddress, size: usize) -> *mut u8 {
        assert!(self.contains(address, size), "{address:?} is not mapped");
        // SAFETY: The offset is not larger than the size of the memory.
        unsafe { self.memory.add(address - self.start) }
    }

    /// Returns where the kernel sees an address.
    #[doc(alias = "GetLinearVirtualAddress", alias = "GetHeapVirtualAddress")]
    pub fn virtual_address(&self, address: PhysicalAddress) -> VirtualAddress {
        VirtualAddress::new(self.pointer(address, 0).expose_provenance() as u64)
    }

    /// Reverses [`LinearMap::virtual_address`].
    ///
    /// # Panics
    ///
    /// Panics if the address is not in this memory.
    #[doc(alias = "GetLinearPhysicalAddress", alias = "GetHeapPhysicalAddress")]
    pub fn physical_address(&self, address: VirtualAddress) -> PhysicalAddress {
        let offset = address - VirtualAddress::new(self.memory.addr() as u64);
        assert!(offset < self.size, "{address:?} is not in the linear map");
        self.start + offset
    }

    /// # Panics
    ///
    /// Panics if the address is not aligned or not in this memory. The other
    /// functions do the same.
    #[inline(always)]
    #[track_caller]
    pub fn word(&self, address: PhysicalAddress) -> &AtomicU64 {
        assert!(address.is_aligned(size_of::<u64>()));
        let word = self.pointer(address, size_of::<u64>()).cast();
        // SAFETY: The pointer is aligned and valid, and all accesses are atomic.
        unsafe { AtomicU64::from_ptr(word) }
    }

    /// Returns words of 64 bits, for example a part of a page table.
    #[inline(always)]
    #[track_caller]
    pub fn long_words(&self, address: PhysicalAddress, count: usize) -> &[AtomicU64] {
        assert!(address.is_aligned(size_of::<u64>()));
        let words = self.pointer(address, count * size_of::<u64>()).cast();
        // SAFETY: As above.
        unsafe { slice::from_raw_parts(words, count) }
    }

    #[track_caller]
    pub fn half_word(&self, address: PhysicalAddress) -> &AtomicU16 {
        &self.half_words(address, 1)[0]
    }

    /// Returns words of 16 bits, for example the references to pages.
    #[track_caller]
    pub fn half_words(&self, address: PhysicalAddress, count: usize) -> &[AtomicU16] {
        assert!(address.is_aligned(size_of::<u16>()));
        let words = self.pointer(address, count * size_of::<u16>()).cast();
        // SAFETY: As above.
        unsafe { slice::from_raw_parts(words, count) }
    }

    /// Returns words of 32 bits, for example those of a message.
    #[track_caller]
    pub fn words(&self, address: PhysicalAddress, count: usize) -> &[AtomicU32] {
        assert!(address.is_aligned(size_of::<u32>()));
        let words = self.pointer(address, count * size_of::<u32>()).cast();
        // SAFETY: The pointer is aligned and valid, and all accesses are atomic.
        unsafe { slice::from_raw_parts(words, count) }
    }

    /// Returns the region of a thread. All of its fields are atomic, so the page
    /// can even be used for something else while there still is a reference.
    pub fn thread_local_region(&self, address: PhysicalAddress) -> &ThreadLocalRegion {
        assert!(address.is_aligned(size_of::<ThreadLocalRegion>()));
        let region = self.pointer(address, size_of::<ThreadLocalRegion>());
        // SAFETY: The pointer is aligned and valid. Any bits are a valid value.
        unsafe { &*region.cast::<ThreadLocalRegion>() }
    }

    /// Sets every byte of a range.
    pub fn fill(&self, address: PhysicalAddress, size: usize, value: u8) {
        // SAFETY: The range is in this memory.
        unsafe { access::fill(self.pointer(address, size), size, value) };
    }

    #[doc(alias = "ClearPageToZero")]
    pub fn clear_page(&self, page: PhysicalAddress) {
        self.fill(page, PAGE_SIZE, 0);
    }

    /// Copies a range to another one. If they overlap, the result has no meaning.
    pub fn copy(&self, to: PhysicalAddress, from: PhysicalAddress, size: usize) {
        let (to, from) = (self.pointer(to, size), self.pointer(from, size));
        // SAFETY: Both ranges are in this memory.
        unsafe { access::copy(to, from, size) };
    }

    pub fn read(&self, from: PhysicalAddress, buffer: &mut [u8]) {
        let from = self.pointer(from, buffer.len());
        // SAFETY: The range is in this memory, and the buffer is as long.
        unsafe { access::copy(buffer.as_mut_ptr(), from, buffer.len()) };
    }

    pub fn write(&self, to: PhysicalAddress, buffer: &[u8]) {
        let to = self.pointer(to, buffer.len());
        // SAFETY: As above.
        unsafe { access::copy(to, buffer.as_ptr(), buffer.len()) };
    }

    /// Copies bytes to a part of words that others can use at the same time.
    pub fn read_words(&self, from: PhysicalAddress, words: &[AtomicU32], part: Range<usize>) {
        let size = part.len();
        assert!(part.end <= size_of_val(words));
        let from = self.pointer(from, size);
        // SAFETY: The part is in the words.
        let to = unsafe { words.as_ptr().cast::<u8>().add(part.start) };
        // SAFETY: Both ranges are valid. The words can change behind a shared
        // reference.
        unsafe { access::copy(to.cast_mut(), from, size) };
    }

    /// Copies bytes from a part of words that others can use at the same time.
    pub fn write_words(&self, to: PhysicalAddress, words: &[AtomicU32], part: Range<usize>) {
        let size = part.len();
        assert!(part.end <= size_of_val(words));
        let to = self.pointer(to, size);
        // SAFETY: The part is in the words.
        let from = unsafe { words.as_ptr().cast::<u8>().add(part.start) };
        // SAFETY: Both ranges are valid.
        unsafe { access::copy(to, from, size) };
    }

    /// Copies memory of the current process to a range.
    pub fn read_user(&self, to: PhysicalAddress, from: ProcessAddress, size: usize) -> Access<()> {
        // SAFETY: The range is in this memory.
        unsafe { user::read_raw(self.pointer(to, size), from, size) }
    }

    /// Copies a range to memory of the current process.
    pub fn write_user(&self, to: ProcessAddress, from: PhysicalAddress, size: usize) -> Access<()> {
        // SAFETY: The range is in this memory, where every byte has a value.
        unsafe { user::write_raw(to, self.pointer(from, size), size) }
    }

    /// Forgets what the caches have for a range, so the next read is from memory.
    /// Writes that are only in a cache get lost.
    pub fn invalidate_cache(&self, address: PhysicalAddress, size: usize) {
        assert!(self.contains(address, size));
        // SAFETY: The range is in this memory. Lost writes are the same as other
        // writes to it at the wrong time.
        unsafe { cache::invalidate(self.virtual_address(address), size) };
    }
}

impl fmt::Debug for LinearMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinearMap")
            .field("start", &self.start)
            .field("size", &self.size)
            .field("memory", &self.memory)
            .finish()
    }
}

#[cfg(any(target_os = "none", target_os = "horizon"))]
mod access {
    use core::arch::asm;

    const ZERO_BLOCK_SIZE: usize = 0x40;

    /// # Safety
    ///
    /// Only atomic values or raw memory may be in the range, which must be valid.
    pub unsafe fn fill(to: *mut u8, size: usize, value: u8) {
        if size == 0 {
            return;
        }
        let is_block = |number: usize| number.is_multiple_of(ZERO_BLOCK_SIZE);
        if value == 0 && is_block(to.addr()) && is_block(size) {
            // SAFETY: This only writes the range. The processor clears 64 bytes
            // at a time.
            unsafe {
                asm!(
                    "2: dc zva, {to}",
                    "add {to}, {to}, #64",
                    "subs {size}, {size}, #64",
                    "b.ne 2b",
                    to = inout(reg) to => _,
                    size = inout(reg) size => _,
                    options(nostack),
                );
            }
            return;
        }
        // SAFETY: This only writes the range.
        unsafe {
            asm!(
                "cmp {size}, #16",
                "b.lo 3f",
                "2: stp {value}, {value}, [{to}], #16",
                "sub {size}, {size}, #16",
                "cmp {size}, #16",
                "b.hs 2b",
                "3: cbz {size}, 5f",
                "4: strb {value:w}, [{to}], #1",
                "subs {size}, {size}, #1",
                "b.ne 4b",
                "5:",
                to = inout(reg) to => _,
                size = inout(reg) size => _,
                value = in(reg) u64::from_ne_bytes([value; 8]),
                options(nostack),
            );
        }
    }

    /// # Safety
    ///
    /// Both ranges must be valid, and only contain atomic values, raw memory or a
    /// buffer that belongs to the caller.
    pub unsafe fn copy(to: *mut u8, from: *const u8, size: usize) {
        // SAFETY: This only reads one range and writes the other one.
        unsafe {
            asm!(
                "subs {size}, {size}, #64",
                "b.lo 3f",
                "2: ldp {a}, {b}, [{from}]",
                "ldp {c}, {d}, [{from}, #16]",
                "ldp {e}, {f}, [{from}, #32]",
                "ldp {g}, {h}, [{from}, #48]",
                "add {from}, {from}, #64",
                "stp {a}, {b}, [{to}]",
                "stp {c}, {d}, [{to}, #16]",
                "stp {e}, {f}, [{to}, #32]",
                "stp {g}, {h}, [{to}, #48]",
                "add {to}, {to}, #64",
                "subs {size}, {size}, #64",
                "b.hs 2b",
                "3: adds {size}, {size}, #56",
                "b.mi 5f",
                "4: ldr {a}, [{from}], #8",
                "str {a}, [{to}], #8",
                "subs {size}, {size}, #8",
                "b.pl 4b",
                "5: adds {size}, {size}, #8",
                "b.eq 7f",
                "6: ldrb {a:w}, [{from}], #1",
                "strb {a:w}, [{to}], #1",
                "subs {size}, {size}, #1",
                "b.ne 6b",
                "7:",
                to = inout(reg) to => _,
                from = inout(reg) from => _,
                size = inout(reg) size => _,
                a = out(reg) _,
                b = out(reg) _,
                c = out(reg) _,
                d = out(reg) _,
                e = out(reg) _,
                f = out(reg) _,
                g = out(reg) _,
                h = out(reg) _,
                options(nostack),
            );
        }
    }
}

/// Only one thread of a simulation runs at a time, so plain accesses are enough.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
mod access {
    /// # Safety
    ///
    /// The range must be valid.
    pub unsafe fn fill(to: *mut u8, size: usize, value: u8) {
        // SAFETY: The caller guarantees this.
        unsafe { to.write_bytes(value, size) };
    }

    /// # Safety
    ///
    /// Both ranges must be valid.
    pub unsafe fn copy(to: *mut u8, from: *const u8, size: usize) {
        // SAFETY: The caller guarantees this.
        unsafe { to.copy_from(from, size) };
    }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::Ordering::Relaxed;

    use super::*;

    #[test]
    fn memory_is_reached_by_physical_address() {
        let start = PhysicalAddress::new(0x8000_0000);
        let map = LinearMap::simulated(start, 4 * PAGE_SIZE);
        map.fill(start + PAGE_SIZE, PAGE_SIZE, 0x5A);
        assert_eq!(map.word(start + PAGE_SIZE - 8).load(Relaxed), 0);
        assert_eq!(map.half_word(start + PAGE_SIZE).load(Relaxed), 0x5A5A);
        map.copy(start + 3, start + PAGE_SIZE, 2);
        assert_eq!(map.word(start).load(Relaxed), 0x5A_5A00_0000);
        map.write(start, b"text");
        let mut buffer = [0; 5];
        map.read(start, &mut buffer);
        assert_eq!(&buffer, b"text\x5A");

        let address = map.virtual_address(start + 0x123);
        assert_eq!(map.physical_address(address), start + 0x123);
        assert!(map.contains(start, 4 * PAGE_SIZE) && !map.contains(start, 4 * PAGE_SIZE + 1));
        assert!(!map.contains(start - 1, 1) && !map.contains(start + 5 * PAGE_SIZE, 0));
    }

    #[test]
    #[should_panic(expected = "is not mapped")]
    fn other_addresses_are_rejected() {
        let start = PhysicalAddress::new(0x8000_0000);
        LinearMap::simulated(start, PAGE_SIZE).clear_page(start + PAGE_SIZE);
    }
}
