// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Objects of the kernel that can be mapped.

use core::fmt;
use core::marker::PhantomData;
use core::mem::ManuallyDrop;
use core::ptr::{slice_from_raw_parts_mut, with_exposed_provenance_mut};

use ams_results::{Error, Result, os, svc};
use ams_svc::{Handle, MemoryPermission};
use ams_svc_user::OwnedHandle;

use super::{check_size, convert};
use crate::address_space::AddressSpace;
use crate::random::random_for_address;
use crate::{abort_with, expect_success};

mod kind {
    use super::*;

    pub trait Kind {
        const NAME: &'static str;
        const MAP_ERRORS: &'static [(Error, Error)];

        /// # Safety
        ///
        /// The destination must be unused address space.
        unsafe fn map(
            object: Handle,
            address: *mut u8,
            size: usize,
            permission: MemoryPermission,
        ) -> Result;

        /// # Safety
        ///
        /// Nothing may access the mapping any more.
        unsafe fn unmap(object: Handle, address: *mut u8, size: usize) -> Result;
    }
}

/// A kind of [`MemoryObject`].
pub trait ObjectKind: kind::Kind {}

macro_rules! object_kinds {
    ($($(#[$meta:meta])* $name:ident($map:ident, $unmap:ident, $errors:expr);)*) => {$(
        $(#[$meta])*
        #[derive(Debug)]
        pub enum $name {}

        impl ObjectKind for $name {}

        impl kind::Kind for $name {
            const NAME: &'static str = stringify!($name);
            const MAP_ERRORS: &'static [(Error, Error)] = $errors;

            unsafe fn map(
                object: Handle,
                address: *mut u8,
                size: usize,
                permission: MemoryPermission,
            ) -> Result {
                // SAFETY: The caller upholds the contract.
                unsafe { ams_svc_user::$map(object, address, size, permission) }
            }

            unsafe fn unmap(object: Handle, address: *mut u8, size: usize) -> Result {
                // SAFETY: The caller upholds the contract.
                unsafe { ams_svc_user::$unmap(object, address, size) }
            }
        }
    )*};
}

const IN_USE: (Error, Error) = (
    svc::INVALID_CURRENT_MEMORY,
    os::INVALID_CURRENT_MEMORY_STATE,
);

object_kinds! {
    /// The kind of [`SharedMemory`].
    Shared(map_shared_memory, unmap_shared_memory, &[IN_USE]);
    /// The kind of [`TransferMemory`].
    Transfer(map_transfer_memory, unmap_transfer_memory, &[
        IN_USE,
        (svc::INVALID_HANDLE, os::INVALID_HANDLE),
        (svc::INVALID_SIZE, os::INVALID_TRANSFER_MEMORY_SIZE),
        (svc::INVALID_STATE, os::INVALID_TRANSFER_MEMORY_STATE),
    ]);
}

#[cfg(target_os = "horizon")]
object_kinds! {
    /// The kind of [`IoRegion`].
    Io(map_io_region, unmap_io_region, &[IN_USE]);
}

/// Memory that is an object of the kernel. It can be mapped once at a time.
///
/// The owner of the memory, other processes or the hardware can change a mapping at any time.
/// [`Self::map`] returns a pointer for that reason. It is valid until [`Self::unmap`] or until the
/// object is dropped.
pub struct MemoryObject<K: ObjectKind> {
    handle: OwnedHandle,
    size: usize,
    address: Option<usize>,
    kind: PhantomData<K>,
}

/// Memory for several processes, which exists as long as one of them has a handle.
#[doc(alias = "SharedMemoryType")]
pub type SharedMemory = MemoryObject<Shared>;

/// Memory that a process lends to another one.
#[doc(alias = "TransferMemoryType")]
pub type TransferMemory = MemoryObject<Transfer>;

/// \[13.0.0+\] Hardware registers or memory of a device.
#[cfg(target_os = "horizon")]
#[doc(alias = "IoRegionType")]
pub type IoRegion = MemoryObject<Io>;

impl<K: ObjectKind> MemoryObject<K> {
    /// Takes an object from another process or from the kernel.
    ///
    /// # Panics
    ///
    /// Panics if the size is zero or not a multiple of a page.
    #[doc(alias = "AttachSharedMemory")]
    #[doc(alias = "AttachTransferMemory")]
    #[doc(alias = "AttachIoRegion")]
    #[doc(alias = "AttachIoRegionHandle")]
    pub fn from_handle(handle: OwnedHandle, size: usize) -> Self {
        check_size(size);
        Self {
            handle,
            size,
            address: None,
            kind: PhantomData,
        }
    }

    /// Unmaps the memory and returns the handle.
    #[doc(alias = "DetachTransferMemory")]
    #[doc(alias = "DetachIoRegionHandle")]
    pub fn into_handle(self) -> OwnedHandle {
        let mut this = ManuallyDrop::new(self);
        this.unmap();
        // SAFETY: The value that owned the handle is never dropped.
        unsafe { OwnedHandle::from_raw(this.handle.raw()) }
    }

    #[doc(alias = "GetSharedMemoryHandle")]
    #[doc(alias = "GetIoRegionHandle")]
    pub fn handle(&self) -> Handle {
        self.handle.raw()
    }

    #[doc(alias = "GetSharedMemorySize")]
    pub fn size(&self) -> usize {
        self.size
    }

    /// Returns the memory if it is mapped.
    #[doc(alias = "GetSharedMemoryAddress")]
    pub fn memory(&self) -> Option<*mut [u8]> {
        let slice =
            |address| slice_from_raw_parts_mut(with_exposed_provenance_mut(address), self.size);
        self.address.map(slice)
    }

    /// Maps the memory and returns it.
    ///
    /// The permission of transfer memory is the one that its owner kept, not the one of the mapping,
    /// which always allows reads and writes.
    ///
    /// # Panics
    ///
    /// Panics if the memory is mapped already, or if the kernel fails for a reason that this crate
    /// does not know, for example because the permission does not fit the object.
    #[doc(alias = "MapSharedMemory")]
    #[doc(alias = "MapTransferMemory")]
    #[doc(alias = "MapIoRegion")]
    pub fn map(&mut self, permission: MemoryPermission) -> Result<*mut [u8]> {
        assert!(self.address.is_none(), "the memory is mapped already");
        let (handle, size) = (self.handle.raw(), self.size);
        let address = AddressSpace::for_mappings(Handle::CURRENT_PROCESS).map_at_random_address(
            size,
            0,
            &mut random_for_address,
            |address| {
                // SAFETY: The kernel only maps memory at a free address.
                let result = unsafe {
                    K::map(
                        handle,
                        with_exposed_provenance_mut(address),
                        size,
                        permission,
                    )
                };
                convert(result, K::MAP_ERRORS)
            },
            |address| unmap::<K>(handle, address, size),
        )?;
        self.address = Some(address);
        Ok(slice_from_raw_parts_mut(
            with_exposed_provenance_mut(address),
            size,
        ))
    }

    /// Unmaps the memory if it is mapped.
    #[doc(alias = "UnmapSharedMemory")]
    #[doc(alias = "UnmapTransferMemory")]
    #[doc(alias = "UnmapIoRegion")]
    pub fn unmap(&mut self) {
        if let Some(address) = self.address.take() {
            unmap::<K>(self.handle.raw(), address, self.size);
        }
    }
}

/// Removes a mapping, which nobody has a reference to.
fn unmap<K: ObjectKind>(object: Handle, address: usize, size: usize) {
    // SAFETY: Only pointers to the mapping were handed out, whose users have to know its lifetime.
    expect_success(unsafe { K::unmap(object, with_exposed_provenance_mut(address), size) });
}

impl<K: ObjectKind> Drop for MemoryObject<K> {
    #[doc(alias = "DestroySharedMemory")]
    #[doc(alias = "DestroyTransferMemory")]
    #[doc(alias = "DestroyIoRegion")]
    fn drop(&mut self) {
        self.unmap();
    }
}

impl<K: ObjectKind> fmt::Debug for MemoryObject<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct(K::NAME)
            .field("handle", &self.handle)
            .field("size", &self.size)
            .field("address", &self.address)
            .finish()
    }
}

impl SharedMemory {
    /// Creates new memory with the permissions of this process and of others.
    ///
    /// # Panics
    ///
    /// Panics if the size is zero or not a multiple of a page, or if the kernel fails for another
    /// reason than a lack of handles or memory.
    #[doc(alias = "CreateSharedMemory")]
    pub fn create(size: usize, own: MemoryPermission, others: MemoryPermission) -> Result<Self> {
        check_size(size);
        let handle = ams_svc_user::create_shared_memory(size, own, others);
        let handle = handle.map_err(|error| match error {
            svc::OUT_OF_HANDLES => os::OUT_OF_HANDLES,
            svc::OUT_OF_RESOURCE => os::OUT_OF_RESOURCE,
            svc::LIMIT_REACHED => os::OUT_OF_MEMORY,
            error => abort_with(error),
        })?;
        Ok(Self::from_handle(handle, size))
    }
}

impl TransferMemory {
    /// Lends memory of this process, which keeps the given access until everybody has closed the
    /// handle. The access of this process only matters for the kernel. The program gives up the
    /// memory for good.
    ///
    /// To get memory back afterwards, use [`ams_svc_user::create_transfer_memory`] and
    /// [`Self::from_handle`].
    ///
    /// # Panics
    ///
    /// Panics if the memory is not made of whole pages, or if the kernel fails for another reason
    /// than a lack of handles or memory.
    #[doc(alias = "CreateTransferMemory")]
    pub fn create(memory: &'static mut [u8], own: MemoryPermission) -> Result<Self> {
        let size = memory.len();
        // SAFETY: The memory belongs to the call, and nobody uses it afterwards.
        let handle =
            unsafe { ams_svc_user::create_transfer_memory(memory.as_mut_ptr(), size, own) };
        let handle = handle.map_err(|error| match error {
            svc::OUT_OF_HANDLES => os::OUT_OF_HANDLES,
            svc::OUT_OF_RESOURCE => os::OUT_OF_TRANSFER_MEMORY,
            error => abort_with(error),
        })?;
        Ok(Self::from_handle(handle, size))
    }
}

#[cfg(target_os = "horizon")]
impl IoRegion {
    /// Creates a region of an I/O pool, at a physical address that belongs to the pool.
    #[doc(alias = "CreateIoRegion")]
    pub fn create(
        pool: Handle,
        physical_address: u64,
        size: usize,
        mapping: ams_svc::MemoryMapping,
        permission: MemoryPermission,
    ) -> Result<Self> {
        let size_64 = size as u64;
        let handle =
            ams_svc_user::create_io_region(pool, physical_address, size_64, mapping, permission)?;
        Ok(Self::from_handle(handle, size))
    }
}
