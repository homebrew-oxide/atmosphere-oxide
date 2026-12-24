// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The kernel, as the clients of `nx-services` and `nx-display` see it.
//!
//! These clients allocate the memory that they share with drivers. This program has little memory
//! when something crashed, so all of theirs is set aside or prepared before.

use alloc::ffi::CString;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use core::time::Duration;

use ams_mem::StaticMemory;
use ams_os::{ConditionVariable, Mutex, flush_data_cache};
use ams_results::{Error, os};
use ams_svc::{BreakReason, Handle, InfoType, MemoryPermission};
use ams_svc_user::with_thread_local_region;
use ams_util::TimeSpan;
use nx_sf::result::{KernelError, LibnxError};
use nx_sf::{
    Closing, Kernel, MessageBuffer, OwnedHandle, Permission, RawHandle, Reply, Result, ResultCode,
    Transport,
};

use crate::display::DRIVER_MEMORY_SIZE;

/// The kernel that this program runs on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Horizon;

fn code(error: Error) -> ResultCode {
    ResultCode::from_raw(error.raw())
}

fn permission(permission: Permission) -> MemoryPermission {
    MemoryPermission::from_bits_retain(permission.bits())
}

fn adopt(handle: OwnedHandle<Horizon>) -> ams_svc_user::OwnedHandle {
    // SAFETY: `into_raw` gives up the only ownership of an open handle.
    unsafe { ams_svc_user::OwnedHandle::from_raw(Handle(handle.into_raw().0)) }
}

/// Threads that wait for a word. All words share this, because it is hardly ever needed.
static WORDS: Mutex<()> = Mutex::new(());
static WORD_CHANGED: ConditionVariable = ConditionVariable::new();

impl Transport for Horizon {
    unsafe fn send(&self, session: RawHandle, request: &MessageBuffer) -> Result<Reply> {
        let words: [u32; 0x40] = bytemuck::pod_read_unaligned(request.as_bytes());
        with_thread_local_region(|region| region.message_buffer().write(0, &words));
        // SAFETY: The request borrows the memory of its descriptors, and the caller vouches for
        // addresses in its data.
        unsafe { ams_svc_user::send_sync_request(Handle(session.0)) }.map_err(code)?;
        let mut words = [0; 0x40];
        with_thread_local_region(|region| region.message_buffer().read(0, &mut words));
        Ok(Reply::new(bytemuck::cast(words)))
    }

    fn close(&self, handle: Closing<Self>) {
        // SAFETY: Only the owner of a handle can create the argument, and it does so once.
        let _ = unsafe { ams_svc_user::close_handle(Handle(handle.raw().0)) };
    }

    fn wait_on(&self, word: &AtomicU32, expected: u32) {
        let mut guard = WORDS.lock();
        if word.load(Relaxed) == expected {
            WORD_CHANGED.wait(&mut guard);
        }
    }

    fn wake_all(&self, _word: &AtomicU32) {
        // A thread that saw the old value under the lock is asleep once the lock is free.
        drop(WORDS.lock());
        WORD_CHANGED.notify_all();
    }
}

impl Kernel for Horizon {
    type SharedMemory = SharedMemory;
    type TransferMemory = TransferMemory;
    type DeviceMemory = DeviceMemory;

    fn connect_to_named_port(&self, name: &str) -> Result<RawHandle> {
        let name = CString::new(name).map_err(|_| KernelError::NotFound.code())?;
        let session = ams_svc_user::connect_to_named_port(&name).map_err(code)?;
        Ok(RawHandle(session.into_raw().0))
    }

    fn wait(&self, handles: &[RawHandle], timeout: Option<Duration>) -> Result<usize> {
        let handles: Vec<_> = handles.iter().map(|handle| Handle(handle.0)).collect();
        let timeout = timeout.map_or(-1, |timeout| TimeSpan::from(timeout).as_nanos());
        ams_svc_user::wait_synchronization(&handles, timeout).map_err(code)
    }

    fn reset_signal(&self, handle: RawHandle) -> Result<()> {
        ams_svc_user::reset_signal(Handle(handle.0)).map_err(code)
    }

    fn sleep(&self, duration: Duration) {
        ams_os::thread::sleep(duration.into());
    }

    fn notify_debugger(&self, error: ResultCode) {
        let info = ams_svc_user::info(InfoType::DEBUGGER_ATTACHED, Handle::INVALID, 0);
        if info.is_ok_and(|is_attached| is_attached != 0) {
            let reason = BreakReason::PANIC.0 | BreakReason::NOTIFICATION_ONLY_FLAG.0;
            let _ = ams_svc_user::break_process(BreakReason(reason), &error.raw().to_ne_bytes());
        }
    }

    fn exit_process(&self) -> ! {
        ams_svc_user::exit_process()
    }

    fn system_tick(&self) -> u64 {
        ams_os::system_tick().0.cast_unsigned()
    }

    fn map_shared_memory(
        &self,
        handle: OwnedHandle<Self>,
        size: usize,
        access: Permission,
    ) -> Result<SharedMemory> {
        let mut memory = ams_os::SharedMemory::from_handle(adopt(handle), size);
        memory.map(permission(access)).map_err(code)?;
        Ok(SharedMemory(memory))
    }

    /// Lends the memory for the graphics driver, which is the only one that needs any.
    fn create_transfer_memory(&self, size: usize, access: Permission) -> Result<TransferMemory> {
        /// Lent memory has to consist of whole pages.
        #[repr(align(0x1000))]
        struct Aligned(StaticMemory<DRIVER_MEMORY_SIZE>);
        #[doc(alias = "g_nv_transfer_memory")]
        static MEMORY: Aligned = Aligned(StaticMemory::new());

        if size != DRIVER_MEMORY_SIZE {
            return Err(LibnxError::OutOfMemory.code());
        }
        let memory = MEMORY.0.take();
        let address = memory.as_ptr().addr() as u64;
        let object = ams_os::TransferMemory::create(memory, permission(access));
        Ok(TransferMemory {
            object: object.map_err(code)?,
            address,
        })
    }

    fn create_transfer_memory_from(&self, _: &[u8], _: Permission) -> Result<TransferMemory> {
        Err(LibnxError::OutOfMemory.code())
    }

    fn map_transfer_memory(
        &self,
        _: OwnedHandle<Self>,
        _: usize,
        _: Permission,
    ) -> Result<TransferMemory> {
        Err(code(os::NOT_SUPPORTED))
    }

    /// Hands out the memory of [`lend_image`] with the picture in it. The GPU gets it at an address
    /// of its own, so it does not matter that the alignment for the processor can be smaller.
    fn allocate_device_memory(
        &self,
        size: usize,
        _alignment: usize,
        _is_cached: bool,
    ) -> Result<DeviceMemory> {
        let image = IMAGE.lock().take().filter(|image| image.len() * 4 >= size);
        image
            .map(DeviceMemory)
            .ok_or(LibnxError::OutOfMemory.code())
    }
}

static IMAGE: Mutex<Option<&'static [AtomicU32]>> = Mutex::new(None);

/// Sets the memory that the next allocation for a device gets, which is an image that is already
/// drawn.
pub fn lend_image(pixels: &'static mut [u32]) {
    let pixels = NonNull::from_mut(pixels);
    // SAFETY: Nothing else has a reference to the memory, and atomics have the same layout.
    let pixels =
        unsafe { NonNull::slice_from_raw_parts(pixels.cast::<AtomicU32>(), pixels.len()).as_ref() };
    *IMAGE.lock() = Some(pixels);
}

/// Mapped memory that another process can write to.
#[derive(Debug)]
pub struct SharedMemory(ams_os::SharedMemory);

impl nx_sf::SharedMemory for SharedMemory {
    fn words(&self) -> &[AtomicU32] {
        let memory = self.0.memory().and_then(NonNull::new);
        let memory = memory.expect("only mapped memory gets here");
        // SAFETY: The kernel mapped this many bytes in whole pages. They stay mapped as long as this
        // value is borrowed, and everybody uses them as atomics.
        unsafe { NonNull::slice_from_raw_parts(memory.cast(), memory.len() / 4).as_ref() }
    }
}

/// Memory of this program that another process uses for good.
#[derive(Debug)]
pub struct TransferMemory {
    object: ams_os::TransferMemory,
    address: u64,
}

impl nx_sf::TransferMemory for TransferMemory {
    fn handle(&self) -> RawHandle {
        RawHandle(self.object.handle().0)
    }

    fn size(&self) -> usize {
        self.object.size()
    }

    fn address(&self) -> u64 {
        self.address
    }

    fn words(&self) -> Option<&[AtomicU32]> {
        None
    }

    fn into_bytes(self) -> Result<Vec<u8>> {
        Err(code(os::NOT_SUPPORTED))
    }
}

/// An image that the display reads.
pub struct DeviceMemory(&'static [AtomicU32]);

impl nx_sf::DeviceMemory for DeviceMemory {
    fn words(&self) -> &[AtomicU32] {
        self.0
    }

    fn address(&self) -> u64 {
        self.0.as_ptr().addr() as u64
    }

    fn flush(&self, range: Range<usize>) {
        flush_data_cache(&self.0[range.start / 4..range.end.div_ceil(4)]);
    }
}

impl fmt::Debug for DeviceMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceMemory")
            .field("address", &self.0.as_ptr())
            .field("size", &size_of_val(self.0))
            .finish()
    }
}
