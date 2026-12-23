// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory for transfers.

use core::fmt;
use core::mem;
use core::ops::{Deref, DerefMut};
use core::ptr::NonNull;

use ams_os::{KernelEvent, Mutex, expect_success, flush_data_cache};
use ams_results::{Result, usb};

use crate::types::{DMA_ALIGNMENT, RING_SIZE, Report, TransferStatus};

/// Memory that the USB controller can read and write.
///
/// The controller works on its own after a transfer started. So the transfer takes the memory out
/// of the buffer, and the buffer is empty until it comes back.
pub struct TransferBuffer {
    memory: &'static mut [u8],
}

impl TransferBuffer {
    /// Takes whole pages of memory, so that nothing else shares a cache line with it.
    ///
    /// # Errors
    ///
    /// [`usb::ALIGNMENT_ERROR`] if the start or the size is not a multiple of [`DMA_ALIGNMENT`].
    pub fn new(memory: &'static mut [u8]) -> Result<Self> {
        let is_aligned = memory.as_ptr().addr().is_multiple_of(DMA_ALIGNMENT)
            && memory.len().is_multiple_of(DMA_ALIGNMENT);
        if !is_aligned {
            return Err(usb::ALIGNMENT_ERROR);
        }
        Ok(Self { memory })
    }

    /// Makes a buffer without memory, which is enough for transfers without data.
    pub const fn empty() -> Self {
        Self { memory: &mut [] }
    }

    /// Returns the memory.
    pub fn into_memory(self) -> &'static mut [u8] {
        self.memory
    }

    /// Splits off the memory from `offset`, which must be a multiple of [`DMA_ALIGNMENT`].
    pub fn split_off(&mut self, offset: usize) -> Result<Self> {
        if !offset.is_multiple_of(DMA_ALIGNMENT) {
            return Err(usb::ALIGNMENT_ERROR);
        }
        if offset > self.memory.len() {
            return Err(usb::INVALID_PARAMETER.error());
        }
        let (start, end) = mem::take(&mut self.memory).split_at_mut(offset);
        self.memory = start;
        Ok(Self { memory: end })
    }
}

impl Deref for TransferBuffer {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.memory
    }
}

impl DerefMut for TransferBuffer {
    fn deref_mut(&mut self) -> &mut [u8] {
        self.memory
    }
}

impl fmt::Debug for TransferBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransferBuffer")
            .field("address", &self.memory.as_ptr())
            .field("size", &self.memory.len())
            .finish()
    }
}

#[derive(Debug)]
struct Transfer {
    id: u32,
    /// The memory of the buffer. The program must not access it before the transfer is over.
    memory: NonNull<[u8]>,
    is_over: bool,
}

// SAFETY: The transfer owns the memory, which is not tied to a thread.
#[allow(unsafe_code)]
unsafe impl Send for Transfer {}

/// The transfers of an endpoint, with their memory. The memory of a transfer that never ends is
/// lost, because the controller could still write to it.
#[derive(Debug)]
pub(crate) struct Transfers(Mutex<[Option<Transfer>; RING_SIZE]>);

impl Transfers {
    pub const fn new() -> Self {
        Self(Mutex::new([const { None }; RING_SIZE]))
    }

    /// Lets `post` start a transfer with the size and the address of the memory.
    ///
    /// The buffer keeps its memory if this fails.
    pub fn start(
        &self,
        buffer: &mut TransferBuffer,
        size: u32,
        post: impl FnOnce(u32, u64) -> Result<u32>,
    ) -> Result<u32> {
        let data = buffer.get(..size as usize);
        flush_data_cache(data.ok_or(usb::INVALID_PARAMETER.error())?);
        // A report must not come before the transfer is in the list.
        let mut transfers = self.0.lock();
        let free = transfers.iter_mut().find(|transfer| transfer.is_none());
        let free = free.ok_or(usb::RESOURCE_BUSY)?;
        let memory = NonNull::from(&mut *buffer.memory);
        let address = match memory.is_empty() {
            true => 0,
            false => memory.cast::<u8>().as_ptr().expose_provenance(),
        };
        let id = post(size, address as u64)?;
        buffer.memory = &mut [];
        *free = Some(Transfer {
            id,
            memory,
            is_over: false,
        });
        Ok(id)
    }

    /// Lets `get` ask the service for transfers that ended, and remembers them.
    pub fn report(&self, get: impl FnOnce() -> Result<Report>) -> Result<Report> {
        let mut transfers = self.0.lock();
        let report = get()?;
        for entry in report.entries() {
            let is_over = matches!(
                entry.status,
                TransferStatus::FINISHED | TransferStatus::CANCELLED | TransferStatus::FAILED
            );
            let mut transfers = transfers.iter_mut().flatten();
            if let Some(transfer) = transfers.find(|transfer| transfer.id == entry.id) {
                transfer.is_over |= is_over;
            }
        }
        Ok(report)
    }

    /// Returns the memory of a transfer that is over.
    pub fn take(&self, id: u32) -> Option<TransferBuffer> {
        let mut transfers = self.0.lock();
        let is_done = |transfer: &mut Transfer| transfer.id == id && transfer.is_over;
        let memory = transfers
            .iter_mut()
            .find_map(|transfer| transfer.take_if(is_done))?
            .memory;
        // SAFETY: The memory came out of an exclusive reference that lives forever, and neither the
        // controller nor the list has it any more.
        #[allow(unsafe_code)]
        let memory = unsafe { &mut *memory.as_ptr() };
        // The processor could have read parts of the memory into the cache ahead of time.
        flush_data_cache(memory);
        Some(TransferBuffer { memory })
    }

    /// Returns whether the controller may still access memory.
    pub fn is_running(&self) -> bool {
        self.0.lock().iter().flatten().any(|other| !other.is_over)
    }

    /// Runs a transfer and returns how many bytes went over.
    ///
    /// The buffer gets its memory back when the transfer is over, successful or not. If the service
    /// signals an end that is not the one of this transfer, the buffer is empty afterwards.
    pub fn run(
        &self,
        buffer: &mut TransferBuffer,
        size: u32,
        post: impl FnOnce(u32, u64) -> Result<u32>,
        completion: &KernelEvent,
        get: impl FnOnce() -> Result<Report>,
    ) -> Result<u32> {
        let id = self.start(buffer, size, post)?;
        completion.wait();
        completion.clear();
        let report = expect_success(self.report(get));
        if let Some(finished) = self.take(id) {
            *buffer = finished;
        }
        match report.entries() {
            [entry] if entry.id == id => match entry.status {
                TransferStatus::FINISHED => Ok(entry.transferred_size),
                TransferStatus::CANCELLED => Err(usb::INTERRUPTED),
                TransferStatus::FAILED => Err(usb::TRANSACTION_ERROR),
                _ => Err(usb::INTERNAL_STATE_ERROR),
            },
            _ => Err(usb::INTERNAL_STATE_ERROR),
        }
    }
}
