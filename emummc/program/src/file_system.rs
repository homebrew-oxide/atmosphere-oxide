// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

//! Functions and data of the file system process.

use core::ffi::c_void;
use core::ops::Range;
use core::ptr::{self, NonNull};
use core::slice;

use ams_emummc::{DmaWindow, FsOffsets, FsVersion, Partition, WINDOW_COUNT, find_window};
use ams_results::{Result, sdmmc};
use ams_sdmmc::{Buffer, SECTOR_SIZE};
use ams_svc_user::Handle;

use crate::dma::find_space;

/// The slots by the numbers that the process uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    #[doc(alias = "FS_SDMMC_EMMC")]
    Mmc,
    #[doc(alias = "FS_SDMMC_SD")]
    SdCard,
    #[doc(alias = "FS_SDMMC_GC")]
    GameCard,
}

impl Slot {
    pub const fn from_raw(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::Mmc),
            1 => Some(Self::SdCard),
            2 => Some(Self::GameCard),
            _ => None,
        }
    }
}

#[repr(C)]
struct AccessorVtable {
    constructor: *const c_void,
    destructor: *const c_void,
    map_device_address_space: *const c_void,
    unmap_device_address_space: *const c_void,
    controller_open: unsafe extern "C" fn(*mut RawAccessor) -> u64,
    controller_close: unsafe extern "C" fn(*mut RawAccessor) -> u64,
    /// Takes the sector, the number of sectors, the buffer, its size and
    /// whether to read.
    read_write: unsafe extern "C" fn(*mut RawAccessor, u64, u64, *mut u8, u64, u64) -> u64,
}

#[repr(C)]
struct RawAccessor {
    vtable: *const AccessorVtable,
    slot: *mut SlotObject,
}

#[repr(C)]
struct SlotObject {
    vtable: *const c_void,
    registers: *const c_void,
    windows: [RawWindow; WINDOW_COUNT],
}

#[derive(Clone, Copy)]
#[repr(C)]
struct RawWindow {
    address: *mut u8,
    size: u64,
    device_address: u64,
}

const _: () = {
    assert!(core::mem::offset_of!(AccessorVtable, controller_open) == 0x20);
    assert!(core::mem::offset_of!(AccessorVtable, read_write) == 0x30);
    assert!(core::mem::offset_of!(SlotObject, windows) == 0x10);
    assert!(size_of::<RawWindow>() == 0x18);
};

/// The driver of the process for one slot.
#[derive(Clone, Copy, Debug)]
pub struct Accessor(NonNull<RawAccessor>);

impl Accessor {
    fn vtable(self) -> *const AccessorVtable {
        // SAFETY: Only `FileSystem::accessor` creates accessors. They live as
        // long as the process.
        unsafe { (*self.0.as_ptr()).vtable }
    }

    fn windows_pointer(self) -> *mut [RawWindow; WINDOW_COUNT] {
        // SAFETY: As for `vtable`.
        let slot = unsafe { (*self.0.as_ptr()).slot };
        // SAFETY: The accessor points to a valid object.
        unsafe { &raw mut (*slot).windows }
    }

    pub fn open(self) -> u64 {
        // SAFETY: As for `vtable`. The table does not change.
        let open = unsafe { (*self.vtable()).controller_open };
        // SAFETY: This is what the hooked function does.
        unsafe { open(self.0.as_ptr()) }
    }

    pub fn close(self) -> u64 {
        // SAFETY: As for `open`.
        let close = unsafe { (*self.vtable()).controller_close };
        // SAFETY: This is what the hooked function does.
        unsafe { close(self.0.as_ptr()) }
    }

    /// Transfers sectors with the driver of the process.
    ///
    /// # Safety
    ///
    /// The buffer must be valid for a read or a write of its size.
    pub unsafe fn read_write(
        self,
        sector: u32,
        count: u32,
        buffer: *mut u8,
        size: u64,
        is_read: bool,
    ) -> u64 {
        // SAFETY: As for `open`.
        let read_write = unsafe { (*self.vtable()).read_write };
        // SAFETY: The caller promises that the buffer is valid.
        unsafe {
            read_write(
                self.0.as_ptr(),
                sector.into(),
                count.into(),
                buffer,
                size,
                is_read.into(),
            )
        }
    }

    fn transfer(self, sector: u32, buffer: &mut Buffer<'_>) -> Result {
        let size = buffer.as_slice().len();
        let (pointer, is_read) = match buffer {
            Buffer::FromDevice(buffer) => (buffer.as_mut_ptr(), true),
            Buffer::ToDevice(buffer) => (buffer.as_ptr().cast_mut(), false),
        };
        let count = (size / SECTOR_SIZE) as u32;
        // SAFETY: The buffer is borrowed, and the driver only changes it if it
        // reads from the card.
        match unsafe { self.read_write(sector, count, pointer, size as u64, is_read) } {
            0 => Ok(()),
            _ => Err(sdmmc::NOT_ACTIVATED),
        }
    }

    /// Returns the memory that the controller can access.
    pub fn windows(self) -> [DmaWindow; WINDOW_COUNT] {
        // SAFETY: The object is valid. It only changes while the process holds
        // the mutex of the slot.
        let windows = unsafe { self.windows_pointer().read() };
        windows.map(|window| DmaWindow {
            address: window.address.expose_provenance(),
            size: window.size as usize,
            device_address: window.device_address,
        })
    }

    /// Transfers through a window, because the controller cannot access the
    /// buffer at the address `range`.
    fn transfer_copied(
        self,
        mut sector: u32,
        mut buffer: Buffer<'_>,
        range: &Range<usize>,
    ) -> Result {
        let mut start = 0;
        while start < range.len() {
            let count = (range.len() - start) / SECTOR_SIZE;
            let (address, size) = find_space(&self.windows(), SECTOR_SIZE, count, range)
                .ok_or(sdmmc::NOT_IMPLEMENTED)?;
            // SAFETY: The process keeps its windows mapped, and nobody else uses
            // them without the lock. The space does not overlap the buffer.
            let space = unsafe {
                slice::from_raw_parts_mut(ptr::with_exposed_provenance_mut(address), size)
            };
            match buffer.slice(start..start + size) {
                Buffer::FromDevice(data) => {
                    self.transfer(sector, &mut Buffer::FromDevice(space))?;
                    data.copy_from_slice(space);
                }
                Buffer::ToDevice(data) => {
                    space.copy_from_slice(data);
                    self.transfer(sector, &mut Buffer::ToDevice(space))?;
                }
            }
            sector += (size / SECTOR_SIZE) as u32;
            start += size;
        }
        Ok(())
    }

    /// Runs `f` while this accessor also knows the window of another one that
    /// has the buffer. Returns `None` if there is no such window or no room for
    /// it.
    pub fn with_window_of<R>(
        self,
        other: Self,
        buffer: &Range<usize>,
        f: impl FnOnce() -> R,
    ) -> Option<R> {
        let i = find_window(&other.windows(), buffer)?;
        let free = self.windows().iter().position(|window| window.size == 0)?;
        // SAFETY: As for `windows`. The index is in bounds.
        let window = unsafe { (*other.windows_pointer())[i] };
        // SAFETY: The caller holds the mutexes of both slots, and all windows
        // are mapped in the same address space.
        unsafe { (*self.windows_pointer())[free] = window };
        let result = f();
        // SAFETY: As above.
        unsafe {
            (*self.windows_pointer())[free] = RawWindow {
                address: ptr::null_mut(),
                size: 0,
                device_address: 0,
            };
        }
        Some(result)
    }
}

/// The process whose requests come here.
#[derive(Clone, Copy, Debug)]
pub struct FileSystem {
    /// The start of its code.
    address: usize,
    offsets: &'static FsOffsets,
}

impl FileSystem {
    /// # Safety
    ///
    /// The code of this version of the process must be at `address`, and its
    /// data behind it.
    #[doc(alias = "populate_function_pointers")]
    pub const unsafe fn new(address: usize, version: FsVersion) -> Self {
        Self {
            address,
            offsets: FsOffsets::new(version),
        }
    }

    const fn pointer<T>(&self, offset: u32) -> *mut T {
        ptr::with_exposed_provenance_mut(self.address + offset as usize)
    }

    #[doc(alias = "sdmmc_accessor_get")]
    pub fn accessor(&self, slot: Slot) -> Option<Accessor> {
        let offset = match slot {
            Slot::Mmc => self.offsets.sdmmc_accessor_nand,
            Slot::SdCard => self.offsets.sdmmc_accessor_sd,
            Slot::GameCard => self.offsets.sdmmc_accessor_gc,
        };
        // SAFETY: `new` promises that this function is there.
        let get = unsafe {
            core::mem::transmute::<*mut (), unsafe extern "C" fn() -> *mut RawAccessor>(
                self.pointer(offset),
            )
        };
        // SAFETY: The function has no parameters and returns a global object.
        NonNull::new(unsafe { get() }).map(Accessor)
    }

    /// Returns the hardware partition that requests for the eMMC are about.
    pub fn active_partition(&self) -> Option<Partition> {
        // SAFETY: `new` promises that this variable is there.
        let raw = unsafe {
            self.pointer::<u32>(self.offsets.active_partition)
                .read_volatile()
        };
        Partition::from_raw(raw)
    }

    /// Returns the device address space of the controllers.
    pub fn device_address_space(&self) -> Handle {
        // SAFETY: `new` promises that this variable is there.
        let raw = unsafe {
            self.pointer::<u32>(self.offsets.sdmmc_das_handle)
                .read_volatile()
        };
        Handle(raw)
    }

    /// Transfers sectors of the SD card with the driver of the process.
    ///
    /// The caller has the lock.
    #[doc(alias = "sdmmc_storage_read")]
    #[doc(alias = "sdmmc_storage_write")]
    pub fn transfer(&self, sector: u32, mut buffer: Buffer<'_>) -> Result {
        let sd_card = self.accessor(Slot::SdCard).ok_or(sdmmc::NO_DEVICE)?;
        let mmc = self.accessor(Slot::Mmc).ok_or(sdmmc::NO_DEVICE)?;
        let range = buffer.as_slice().as_ptr_range();
        let range = range.start.addr()..range.end.addr();
        if find_window(&sd_card.windows(), &range).is_some() {
            return sd_card.transfer(sector, &mut buffer);
        }
        // Requests for the eMMC use memory that the driver of the SD card does
        // not know.
        let result = sd_card.with_window_of(mmc, &range, || sd_card.transfer(sector, &mut buffer));
        if let Some(result) = result {
            return result;
        }
        sd_card.transfer_copied(sector, buffer, &range)
    }

    /// Waits until no other thread uses the controllers.
    ///
    /// The mutexes are recursive. Without `with_sd_card` the process takes care
    /// of the one for the SD card.
    #[doc(alias = "mutex_lock_handler")]
    pub fn lock(&self, with_sd_card: bool) -> Lock<'_> {
        if with_sd_card {
            self.lock_mutex(self.offsets.sd_mutex);
        }
        self.lock_mutex(self.offsets.nand_mutex);
        Lock {
            file_system: self,
            has_sd_card: with_sd_card,
        }
    }

    fn lock_mutex(&self, mutex: u32) {
        self.call_with_mutex(self.offsets.lock_mutex, mutex);
    }

    fn unlock_mutex(&self, mutex: u32) {
        self.call_with_mutex(self.offsets.unlock_mutex, mutex);
    }

    fn call_with_mutex(&self, function: u32, mutex: u32) {
        // SAFETY: `new` promises that this function is there.
        let function = unsafe {
            core::mem::transmute::<*mut (), unsafe extern "C" fn(*mut c_void)>(
                self.pointer(function),
            )
        };
        // SAFETY: Both functions take a pointer to a mutex, and only `Lock`
        // unlocks what was locked here.
        unsafe { function(self.pointer(mutex)) };
    }
}

/// Keeps other threads away from the controllers.
#[derive(Debug)]
#[doc(alias = "mutex_unlock_handler")]
pub struct Lock<'a> {
    file_system: &'a FileSystem,
    has_sd_card: bool,
}

impl Lock<'_> {
    /// Unlocks only the mutex of the SD card.
    pub fn release_sd_card(&mut self) {
        if core::mem::take(&mut self.has_sd_card) {
            self.file_system
                .unlock_mutex(self.file_system.offsets.sd_mutex);
        }
    }
}

impl Drop for Lock<'_> {
    fn drop(&mut self) {
        self.file_system
            .unlock_mutex(self.file_system.offsets.nand_mutex);
        self.release_sd_card();
    }
}
