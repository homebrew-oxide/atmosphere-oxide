// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Parts of devices that a driver hands out to other processes.

use core::sync::atomic::AtomicBool;
use core::sync::atomic::Ordering::{Acquire, Release};

use ams_kern_base::mutex::LightMutex;
use ams_kern_base::slab::{KRef, Kind, Object, Slab};
use ams_kern_core::address::{PhysicalAddress, ProcessAddress};
use ams_results::{Result, svc};
use ams_svc::{IoPoolType, MemoryMapping, MemoryPermission};

use crate::current;
use crate::process::mapped::MappedObject;

/// The start and the size of the range that each pool can give regions of.
const RANGES: [(u64, u64); IoPoolType::COUNT] = [(0x1200_0000, 224 << 20)];

/// There can only be one pool of each type.
static IS_USED: [AtomicBool; IoPoolType::COUNT] =
    [const { AtomicBool::new(false) }; IoPoolType::COUNT];

/// The right to create regions of a range of devices.
#[derive(Debug)]
#[doc(alias = "KIoPool")]
pub struct IoPool {
    index: Option<usize>,
    /// Held while a region is added.
    regions: LightMutex<()>,
}

/// A part of a device that one process at a time can map.
#[derive(Debug)]
#[doc(alias = "KIoRegion")]
pub struct IoRegion {
    pool: Option<KRef<IoPool>>,
    address: PhysicalAddress,
    size: usize,
    mapping: MemoryMapping,
    permission: MemoryPermission,
    is_mapped: LightMutex<bool>,
}

impl Object for IoPool {
    const KIND: Kind = Kind::IoPool;
    const EMPTY: Self = Self {
        index: None,
        regions: LightMutex::new(()),
    };
    type Leftover = ();

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<IoPool> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) {
        if let Some(index) = self.index.take() {
            IS_USED[index].store(false, Release);
        }
    }
}

impl Object for IoRegion {
    const KIND: Kind = Kind::IoRegion;
    const EMPTY: Self = Self {
        pool: None,
        address: PhysicalAddress::NULL,
        size: 0,
        mapping: MemoryMapping::IO_REGISTER,
        permission: MemoryPermission::NONE,
        is_mapped: LightMutex::new(false),
    };
    type Leftover = Option<KRef<IoPool>>;

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<IoRegion> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) -> Self::Leftover {
        *self.is_mapped.get_mut() = false;
        self.pool.take()
    }
}

impl IoPool {
    /// Creates the pool of a type, if there is none yet.
    pub fn new(pool_type: IoPoolType) -> Result<KRef<Self>> {
        let index = pool_type.0 as usize;
        let is_used = IS_USED.get(index).ok_or(svc::NOT_FOUND)?;
        let mut pool = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        if is_used.swap(true, Acquire) {
            return Err(svc::BUSY);
        }
        pool.index = Some(index);
        Ok(pool.share())
    }

    fn contains(&self, address: PhysicalAddress, size: usize) -> bool {
        let (start, len) = RANGES[self.index.expect("the pool is not set up")];
        let end = address.checked_add(size);
        address.get() >= start && end.is_some_and(|end| end.get() <= start + len)
    }
}

impl IoRegion {
    /// Takes a part of a pool that no other region has. `permission` is the most
    /// that a process can have when it maps the region.
    pub fn new(
        pool: &KRef<IoPool>,
        address: PhysicalAddress,
        size: usize,
        mapping: MemoryMapping,
        permission: MemoryPermission,
    ) -> Result<KRef<Self>> {
        let mut region = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        if !pool.contains(address, size) {
            return Err(svc::INVALID_MEMORY_REGION);
        }
        region.address = address;
        region.size = size;
        region.mapping = mapping;
        region.permission = permission;

        // New regions become visible to others only when they are shared.
        let _regions = pool.regions.lock();
        if Self::slab().iter().any(|other| {
            other.pool.as_ref().is_some_and(|other| other.is(pool)) && other.overlaps(address, size)
        }) {
            return Err(svc::BUSY);
        }
        region.pool = Some(pool.clone());
        Ok(region.share())
    }

    fn overlaps(&self, address: PhysicalAddress, size: usize) -> bool {
        self.address < address + size && address < self.address + self.size
    }

    pub fn address(&self) -> PhysicalAddress {
        self.address
    }

    pub fn size(&self) -> usize {
        self.size
    }

    /// Maps the region for the current process, which keeps it until its end or
    /// until [`IoRegion::unmap`].
    pub fn map(
        this: &KRef<Self>,
        address: ProcessAddress,
        size: usize,
        permission: MemoryPermission,
    ) -> Result {
        if !this.permission.contains(permission) {
            return Err(svc::INVALID_NEW_MEMORY_PERMISSION);
        }
        if size != this.size {
            return Err(svc::INVALID_SIZE);
        }
        let mut is_mapped = this.is_mapped.lock();
        if *is_mapped {
            return Err(svc::INVALID_STATE);
        }
        let process = current::process();
        let kept = process.keep_mapped(MappedObject::IoRegion(this.clone()))?;
        process.page_table().map_io_region(
            address,
            this.address,
            size,
            this.mapping,
            permission,
        )?;
        kept.commit();
        *is_mapped = true;
        Ok(())
    }

    /// Ends the mapping of the current process.
    pub fn unmap(this: &KRef<Self>, address: ProcessAddress, size: usize) -> Result {
        if size != this.size {
            return Err(svc::INVALID_SIZE);
        }
        let mut is_mapped = this.is_mapped.lock();
        let process = current::process();
        process
            .page_table()
            .unmap_io_region(address, this.address, size, this.mapping)?;
        process.release_mapped(&MappedObject::IoRegion(this.clone()));
        *is_mapped = false;
        Ok(())
    }
}
