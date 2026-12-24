// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory from other parts of the system for the builds of some games.
//!
//! The heap of the program is too small for games with very many files. While such a game starts,
//! the process manager leaves a part of its memory to this program, and `memlet` lends memory of
//! the applets. A [`BuildHeap`] takes memory from there first. A region goes back to where it came
//! from when nothing in it is in use any more.

use alloc::alloc::{AllocError, Allocator, Global, Layout};
use alloc::sync::Arc;
use core::fmt;
use core::ops::Range;
use core::ptr::NonNull;

use ams_mem::StandardAllocator;
use ams_os::expect_success;
use ams_os::memory::{MemoryBlock, SharedMemory, set_memory_heap_size};
use ams_results::Result;
use ams_svc::MemoryPermission;

/// What keeps the memory of a region mapped. It gives the memory back on drop.
#[expect(dead_code, reason = "only the drop matters")]
enum Mapping {
    Block(MemoryBlock),
    ProcessHeap(ProcessHeap),
    Shared(SharedMemory),
}

/// All of the heap of the process, which only has a size while this exists.
struct ProcessHeap(Option<MemoryBlock>);

impl Drop for ProcessHeap {
    #[doc(alias = "UnmapByHeap")]
    fn drop(&mut self) {
        self.0 = None;
        expect_success(set_memory_heap_size(0));
    }
}

/// Memory of its own with an allocator for it.
pub struct Region {
    allocator: StandardAllocator,
    range: Range<usize>,
    _mapping: Mapping,
}

impl Region {
    fn new(memory: *mut [u8], mapping: Mapping) -> Self {
        let start = memory.cast::<u8>().addr();
        let allocator = StandardAllocator::new();
        // SAFETY: The mapping owns the memory and nobody else has a pointer to it. It lives as long
        // as the region, and so do all users of the allocator, because they hold the region.
        allocator.initialize(unsafe { &mut *memory });
        Self {
            allocator,
            range: start..start + memory.len(),
            _mapping: mapping,
        }
    }

    pub fn from_block(mut block: MemoryBlock) -> Self {
        let memory: *mut [u8] = &mut *block;
        Self::new(memory, Mapping::Block(block))
    }

    /// Uses the heap that the kernel gives to the process, which nothing else uses here.
    #[doc(alias = "MapByHeap")]
    pub fn from_process_heap(size: usize) -> Result<Self> {
        set_memory_heap_size(size)?;
        let mut heap = ProcessHeap(None);
        let memory: *mut [u8] = &mut **heap.0.insert(MemoryBlock::from_heap(size)?);
        Ok(Self::new(memory, Mapping::ProcessHeap(heap)))
    }

    /// Uses shared memory that no other process maps.
    ///
    /// # Safety
    ///
    /// Nobody else may change the memory.
    pub unsafe fn from_shared(mut memory: SharedMemory) -> Result<Self> {
        let mapped = memory.map(MemoryPermission::READ_WRITE)?;
        Ok(Self::new(mapped, Mapping::Shared(memory)))
    }

    pub fn size(&self) -> usize {
        self.range.len()
    }
}

impl fmt::Debug for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Region")
            .field("size", &self.size())
            .finish()
    }
}

/// The memory for a build and for what stays after it.
///
/// Every list with this allocator keeps the regions alive.
#[derive(Clone, Debug, Default)]
#[doc(alias = "TrackedAllocator")]
pub struct BuildHeap {
    /// Only for the time of the build.
    pub applet: Option<Arc<Region>>,
    pub application: Option<Arc<Region>>,
    pub system: Option<Arc<Region>>,
}

impl BuildHeap {
    /// Returns the heap for what stays after the build.
    #[doc(alias = "CanAllocateFromDynamicAppletHeap")]
    pub fn lasting(&self) -> Self {
        Self {
            applet: None,
            ..self.clone()
        }
    }

    fn regions(&self) -> impl Iterator<Item = &Region> {
        [&self.applet, &self.application, &self.system]
            .into_iter()
            .flatten()
            .map(|region| &**region)
    }
}

// SAFETY: The blocks of the allocators do not overlap and stay until they are freed or until the
// region is gone, which the clones of the heap share. The rest is up to the global heap.
unsafe impl Allocator for BuildHeap {
    #[doc(alias = "AllocateTracked")]
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        if layout.size() > 0
            && let Some(block) = self
                .regions()
                .find_map(|region| region.allocator.allocate(layout))
        {
            return Ok(NonNull::slice_from_raw_parts(block, layout.size()));
        }
        Global.allocate(layout)
    }

    #[doc(alias = "FreeTracked")]
    unsafe fn deallocate(&self, block: NonNull<u8>, layout: Layout) {
        let owner = self
            .regions()
            .find(|region| layout.size() > 0 && region.range.contains(&block.addr().get()));
        match owner {
            // SAFETY: The block came from this region, and the caller does not use it any more.
            Some(region) => unsafe { region.allocator.free(block) },
            // SAFETY: Blocks that are not in a region came from the global heap.
            None => unsafe { Global.deallocate(block, layout) },
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::*;

    fn region(size: usize) -> Arc<Region> {
        Arc::new(Region::from_block(
            MemoryBlock::from_unsafe_pool(size).unwrap(),
        ))
    }

    #[test]
    fn lists_use_the_regions_in_order() {
        ams_svc_user::simulation::run(|| {
            let heap = BuildHeap {
                applet: Some(region(0x10000)),
                application: Some(region(0x40000)),
                system: Some(region(0x10000)),
            };
            let place = |list: &Vec<u8, BuildHeap>| {
                let address = list.as_ptr().addr();
                heap.regions()
                    .position(|region| region.range.contains(&address))
            };

            let small = Vec::<u8, _>::with_capacity_in(0x8000, heap.clone());
            assert_eq!(place(&small), Some(0));
            let lasting = Vec::<u8, _>::with_capacity_in(0x8000, heap.lasting());
            assert_eq!(place(&lasting), Some(1));
            let large = Vec::<u8, _>::with_capacity_in(0x20000, heap.clone());
            assert_eq!(place(&large), Some(1));
            let too_large = Vec::<u8, _>::with_capacity_in(0x80000, heap.clone());
            assert_eq!(place(&too_large), None);

            drop((small, lasting, large, too_large));
            for region in heap.regions() {
                let mut blocks = 0;
                region.allocator.for_each_block(|_, _| blocks += 1);
                assert_eq!(blocks, 0);
            }
        });
    }

    #[test]
    fn a_region_stays_as_long_as_a_list_in_it() {
        ams_svc_user::simulation::run(|| {
            let application = region(0x10000);
            let weak = Arc::downgrade(&application);
            let heap = BuildHeap {
                application: Some(application),
                ..BuildHeap::default()
            };
            let mut list = Vec::with_capacity_in(4, heap);
            list.extend_from_slice(b"text");
            assert!(weak.upgrade().is_some());
            assert_eq!(list, b"text");
            drop(list);
            assert!(weak.upgrade().is_none());
        });
    }
}
