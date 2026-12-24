// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Address spaces of devices that processes have handles for.

use core::ops::Deref;

use ams_kern_base::slab::{KRef, Kind, Object, Slab};
use ams_kern_memory::device_space::DeviceAddressSpace;
use ams_results::{Result, svc};

use crate::smmu::SmmuTable;

/// An address space of devices.
#[derive(Debug)]
#[doc(alias = "KDeviceAddressSpace")]
pub struct DeviceSpace(Option<DeviceAddressSpace<SmmuTable>>);

impl Object for DeviceSpace {
    const KIND: Kind = Kind::DeviceAddressSpace;
    const EMPTY: Self = Self(None);
    type Leftover = ();

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<DeviceSpace> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) {
        self.0 = None;
    }
}

impl DeviceSpace {
    /// Creates an address space without any memory.
    pub fn create(start: u64, size: u64) -> Result<KRef<Self>> {
        let mut space = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        let table = SmmuTable::new(start, size)?;
        space.0 = Some(DeviceAddressSpace::new(table, start, size));
        Ok(space.share())
    }
}

impl Deref for DeviceSpace {
    type Target = DeviceAddressSpace<SmmuTable>;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref().expect("the address space is set up")
    }
}
