// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Objects of the kernel that can be mapped.

use core::fmt;
use core::marker::PhantomData;
use core::mem::ManuallyDrop;
use core::ptr::{slice_from_raw_parts_mut, with_exposed_provenance_mut};
use core::sync::atomic::{
    AtomicU32,
    Ordering::{Acquire, Relaxed, Release},
    fence,
};

use ams_results::{Error, Result, os, svc};
use ams_svc::{Handle, MemoryPermission};
use ams_svc_user::OwnedHandle;
use bytemuck::Pod;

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

/// A kind of memory object that is ordinary memory, and not hardware.
pub trait DataKind: ObjectKind {
    /// Whether the kernel ignores the permission when it maps the memory.
    #[doc(hidden)]
    const IS_ALWAYS_WRITABLE: bool;
}

impl DataKind for Shared {
    const IS_ALWAYS_WRITABLE: bool = false;
}

impl DataKind for Transfer {
    const IS_ALWAYS_WRITABLE: bool = true;
}

#[derive(Clone, Copy)]
struct Mapping {
    address: usize,
    /// It is a function so that a program which never maps an object does not contain the call that
    /// unmaps it.
    unmap: fn(Handle, usize, usize),
}

/// Memory that is an object of the kernel. It can be mapped once at a time.
///
/// The owner of the memory, other processes or the hardware can change a mapping at any time, so
/// there are no references to it. [`Self::read`] and [`Self::write`] copy data. [`Self::map`] also
/// returns a pointer for other uses. It is valid until [`Self::unmap`] or until the object is
/// dropped.
pub struct MemoryObject<K: ObjectKind> {
    handle: OwnedHandle,
    size: usize,
    mapping: Option<Mapping>,
    /// The permission of the mapping.
    permission: MemoryPermission,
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
            mapping: None,
            permission: MemoryPermission::NONE,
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
        self.mapping.map(|mapping| {
            slice_from_raw_parts_mut(with_exposed_provenance_mut(mapping.address), self.size)
        })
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
        assert!(self.mapping.is_none(), "the memory is mapped already");
        let (handle, size) = (self.handle.raw(), self.size);
        let address = AddressSpace::for_mappings().map_at_random_address(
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
        self.mapping = Some(Mapping {
            address,
            unmap: unmap::<K>,
        });
        self.permission = permission;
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
        if let Some(mapping) = self.mapping.take() {
            (mapping.unmap)(self.handle.raw(), mapping.address, self.size);
        }
    }
}

/// Access to mapped memory in units of four bytes, each of which is read or written at once.
///
/// All of these functions panic if the memory is not mapped, if the value is not inside of it, or if
/// the offset or the size of the value is not a multiple of four bytes. Those that write panic if
/// the mapping is read-only.
impl<K: DataKind> MemoryObject<K> {
    /// Returns `count` units from an offset on.
    fn words(&self, offset: usize, size: usize) -> &[AtomicU32] {
        const WORD_SIZE: usize = size_of::<u32>();

        assert!(
            offset.is_multiple_of(WORD_SIZE) && size.is_multiple_of(WORD_SIZE),
            "the value is not made of whole words"
        );
        let memory = self.memory().expect("the memory is not mapped");
        let words = slice_from_raw_parts_mut(memory.cast(), memory.len() / WORD_SIZE);
        // SAFETY: The mapping has this size, is aligned to a page and stays until `self` changes.
        // Others may change the memory, which is fine for atomics.
        let words: &[AtomicU32] = unsafe { &*words };
        &words[offset / WORD_SIZE..][..size / WORD_SIZE]
    }

    fn writable_words(&self, offset: usize, size: usize) -> &[AtomicU32] {
        assert!(
            K::IS_ALWAYS_WRITABLE || self.permission.contains(MemoryPermission::WRITE),
            "the memory is read-only"
        );
        self.words(offset, size)
    }

    /// Returns the value at an offset. If somebody writes it at the same time, it can be a mixture.
    pub fn read<T: Pod>(&self, offset: usize) -> T {
        load(self.words(offset, size_of::<T>()))
    }

    /// Writes a value to an offset.
    pub fn write<T: Pod>(&self, offset: usize, value: &T) {
        store(self.writable_words(offset, size_of::<T>()), value);
    }

    /// Returns the last value that [`Self::write_versioned`] wrote to the same offset, always as a
    /// whole.
    #[doc(alias = "LoadFromLockFreeAtomicType")]
    pub fn read_versioned<T: Pod>(&self, offset: usize) -> T {
        let (counter, copies) = split::<T>(self.words(offset, versioned_size::<T>()));
        loop {
            let count = counter.load(Relaxed);
            fence(Acquire);
            let value = load(copies[count as usize % 2]);
            fence(Acquire);
            if counter.load(Relaxed) == count {
                return value;
            }
        }
    }

    /// Replaces a value that others read with [`Self::read_versioned`]. Only one thread may do this
    /// at a time, or readers can get a mixture.
    ///
    /// The value takes [`versioned_size`] bytes. There are two copies and a counter in front of
    /// them, which tells which one is complete. Memory with zeros has the value zero.
    #[doc(alias = "StoreToLockFreeAtomicType")]
    pub fn write_versioned<T: Pod>(&self, offset: usize, value: &T) {
        let (counter, copies) = split::<T>(self.writable_words(offset, versioned_size::<T>()));
        let count = counter.load(Relaxed).wrapping_add(1);
        // Readers of the copy must see that the counter has left it before it changes.
        fence(Release);
        store(copies[count as usize % 2], value);
        fence(Release);
        counter.store(count, Relaxed);
    }
}

/// Returns the size of a value that [`MemoryObject::write_versioned`] writes.
#[doc(alias = "LockFreeAtomicType")]
#[must_use]
pub const fn versioned_size<T>() -> usize {
    copies_offset::<T>() + 2 * size_of::<T>()
}

const fn copies_offset<T>() -> usize {
    size_of::<u32>().next_multiple_of(align_of::<T>())
}

fn split<T>(words: &[AtomicU32]) -> (&AtomicU32, [&[AtomicU32]; 2]) {
    let copies = &words[copies_offset::<T>() / size_of::<u32>()..];
    (&words[0], copies.split_at(copies.len() / 2).into())
}

fn load<T: Pod>(words: &[AtomicU32]) -> T {
    let mut value = T::zeroed();
    let (target, _) = bytemuck::bytes_of_mut(&mut value).as_chunks_mut();
    for (bytes, word) in target.iter_mut().zip(words) {
        *bytes = word.load(Relaxed).to_ne_bytes();
    }
    value
}

fn store<T: Pod>(words: &[AtomicU32], value: &T) {
    let (source, _) = bytemuck::bytes_of(value).as_chunks();
    for (bytes, word) in source.iter().zip(words) {
        word.store(u32::from_ne_bytes(*bytes), Relaxed);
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
            .field("address", &self.mapping.map(|mapping| mapping.address))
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
