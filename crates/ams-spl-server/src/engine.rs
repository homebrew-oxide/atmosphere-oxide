// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Encryption with the security engine, which reads and writes memory itself.

use core::sync::atomic::AtomicU8;

use ams_os::{ClearMode, InterruptEvent, MEMORY_PAGE_SIZE, flush_data_cache};
use ams_results::{Result, spl};
use ams_spl::IvCtr;
use ams_spl::smc::AsyncOperation;
use ams_svc::MemoryPermission;
use bytemuck::{Pod, Zeroable};

use crate::platform::{EngineMemory, Platform};

/// The kernel maps memory for devices without more tables if the offset in such a block stays.
#[doc(alias = "DeviceAddressSpaceAlign")]
const BLOCK_SIZE: usize = 0x40_0000;

const WORK_BUFFER_START: u32 = 0x8000_0000;
#[doc(alias = "ComputeAesInMapBase")]
const INPUT_START: u32 = 0x9000_0000;
#[doc(alias = "ComputeAesOutMapBase")]
const OUTPUT_START: u32 = 0xC000_0000;
#[doc(alias = "ComputeAesSizeMax")]
const MAX_MAPPING_SIZE: usize = (OUTPUT_START - INPUT_START) as usize;

/// Memory for arguments of the secure monitor. It has a page of its own, because the monitor only
/// takes buffers within a page, and because the security engine can access all of the page.
#[repr(C, align(0x1000))]
pub struct WorkBuffer(pub [u8; Self::SIZE]);

impl WorkBuffer {
    #[doc(alias = "WorkBufferSizeMax")]
    pub const SIZE: usize = 0x800;
}

const _: () = assert!(size_of::<WorkBuffer>() == MEMORY_PAGE_SIZE);

/// One part of the memory that an operation goes through.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "SeLinkedListEntry")]
struct ListEntry {
    /// The number of entries after this one.
    remaining: u32,
    address: u32,
    size: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "SeCryptContext")]
struct CryptContext {
    input: ListEntry,
    output: ListEntry,
}

/// The input and output of [`Engine::process_block`].
const BLOCK_INPUT: usize = 0x20;
const BLOCK_OUTPUT: usize = 0x30;
const BLOCK_END: usize = 0x40;

/// Memory of a client that stays mapped during a request.
#[derive(Clone, Copy)]
pub struct ClientMemory {
    pub address: usize,
    pub size: usize,
}

impl ClientMemory {
    /// Returns the pages with the memory.
    fn pages(self) -> (usize, usize) {
        let start = self.address & !(MEMORY_PAGE_SIZE - 1);
        let end = (self.address + self.size).next_multiple_of(MEMORY_PAGE_SIZE);
        (start, end - start)
    }

    /// # Safety
    ///
    /// The memory must be mapped.
    unsafe fn flush(self) {
        let pointer = core::ptr::with_exposed_provenance::<AtomicU8>(self.address);
        // SAFETY: The memory is mapped, and other processes may change atomics at any time.
        flush_data_cache(unsafe { core::slice::from_raw_parts(pointer, self.size) });
    }
}

const fn device_address(start: u32, address: usize) -> u32 {
    start + (address % BLOCK_SIZE) as u32
}

pub struct Engine<P: Platform> {
    memory: P::EngineMemory,
    interrupt: InterruptEvent,
    work_buffer: u32,
}

impl<P: Platform> Engine<P> {
    /// # Safety
    ///
    /// The work buffer must stay where it is for as long as the process runs.
    #[doc(alias = "InitializeAsyncOperation")]
    #[doc(alias = "InitializeDeviceAddressSpace")]
    pub unsafe fn new(platform: &P, interrupt: i32, work_buffer: &mut WorkBuffer) -> Self {
        let interrupt = InterruptEvent::new(interrupt, ClearMode::Auto);
        let memory = platform.attach_engine();
        let address = core::ptr::from_mut(work_buffer).expose_provenance();
        let mapped = device_address(WORK_BUFFER_START, address);
        // SAFETY: The buffer stays there and has all of the page. The engine only accesses it in
        // operations that this type starts.
        unsafe {
            memory.map(
                address,
                MEMORY_PAGE_SIZE,
                mapped,
                MemoryPermission::READ_WRITE,
            )
        };
        Self {
            memory,
            interrupt,
            work_buffer: mapped,
        }
    }

    /// Waits for the end of an operation without output.
    #[doc(alias = "WaitAndGetResult")]
    pub fn finish(&self, monitor: &P, operation: AsyncOperation) -> Result {
        self.interrupt.wait();
        monitor.operation_result(operation)?
    }

    /// Waits for the end of an operation and gets its output.
    #[doc(alias = "WaitAndGetResultData")]
    pub fn finish_with_output(
        &self,
        monitor: &P,
        operation: AsyncOperation,
        output: &mut [u8],
    ) -> Result {
        self.interrupt.wait();
        monitor.operation_output(operation, output)?
    }

    /// Runs one operation on memory that the engine can reach.
    ///
    /// # Safety
    ///
    /// The engine must be able to access the memory of both entries during the call.
    unsafe fn compute_aes(
        &self,
        monitor: &P,
        work_buffer: &mut WorkBuffer,
        mode: u32,
        iv: &IvCtr,
        context: CryptContext,
    ) -> Result {
        let bytes = bytemuck::bytes_of(&context);
        work_buffer.0[..bytes.len()].copy_from_slice(bytes);
        flush_data_cache(&work_buffer.0[..BLOCK_END]);
        // The engine may write to the buffer from now on.
        core::ptr::from_mut(work_buffer).expose_provenance();

        let input_list = self.work_buffer;
        let output_list = self.work_buffer + size_of::<ListEntry>() as u32;
        let size = context.input.size as usize;
        // SAFETY: Both lists are in the work buffer, which the engine can reach, and the caller
        // promises this for the memory in them. This function only returns after the end.
        let operation = unsafe { monitor.compute_aes(output_list, mode, iv, input_list, size) }?;
        self.finish(monitor, operation)
    }

    /// Processes a single block, which goes through the work buffer.
    #[doc(alias = "DecryptAes")]
    pub fn process_block(
        &self,
        monitor: &P,
        work_buffer: &mut WorkBuffer,
        mode: u32,
        block: &[u8; 0x10],
    ) -> Result<[u8; 0x10]> {
        work_buffer.0[BLOCK_INPUT..BLOCK_OUTPUT].copy_from_slice(block);
        let entry = |offset: usize| ListEntry {
            remaining: 0,
            address: self.work_buffer + offset as u32,
            size: block.len() as u32,
        };
        let context = CryptContext {
            input: entry(BLOCK_INPUT),
            output: entry(BLOCK_OUTPUT),
        };
        // SAFETY: Both blocks are in the work buffer.
        unsafe { self.compute_aes(monitor, work_buffer, mode, &IvCtr::default(), context) }?;
        let output = &work_buffer.0[BLOCK_OUTPUT..BLOCK_END];
        flush_data_cache(output);
        Ok(bytemuck::pod_read_unaligned(output))
    }

    /// Processes memory of a client. The output may be longer than the input.
    ///
    /// # Safety
    ///
    /// Both must be memory for the current request, and the kernel must allow devices to access it.
    #[doc(alias = "ComputeCtr")]
    pub unsafe fn process_memory(
        &self,
        monitor: &P,
        work_buffer: &mut WorkBuffer,
        mode: u32,
        iv: &IvCtr,
        input: ClientMemory,
        output: ClientMemory,
    ) -> Result {
        let mappings = [
            (input, INPUT_START, MemoryPermission::READ),
            (output, OUTPUT_START, MemoryPermission::WRITE),
        ];
        if mappings
            .iter()
            .any(|(memory, ..)| memory.pages().1 > MAX_MAPPING_SIZE)
        {
            return Err(spl::INVALID_BUFFER_SIZE);
        }
        for (memory, start, permission) in mappings {
            let (address, size) = memory.pages();
            let mapped = device_address(start, address);
            // SAFETY: The caller promises that this is memory for the engine. It is unmapped below,
            // when the operation is over.
            unsafe { self.memory.map(address, size, mapped, permission) };
            // SAFETY: The memory belongs to the current request.
            unsafe { memory.flush() };
        }

        let entry = |memory: ClientMemory, start| ListEntry {
            remaining: 0,
            address: device_address(start, memory.address),
            size: memory.size as u32,
        };
        let context = CryptContext {
            input: entry(input, INPUT_START),
            output: entry(output, OUTPUT_START),
        };
        // SAFETY: The memory has just been mapped.
        let result = unsafe { self.compute_aes(monitor, work_buffer, mode, iv, context) };

        // SAFETY: The memory is still mapped here.
        unsafe { output.flush() };
        for (memory, start, _) in mappings.into_iter().rev() {
            let (address, size) = memory.pages();
            let mapped = device_address(start, address);
            // SAFETY: The engine is done with the operation.
            unsafe { self.memory.unmap(address, size, mapped) };
        }
        result
    }
}
