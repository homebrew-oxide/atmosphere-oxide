// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Copying messages between threads, as `kern_k_server_session.cpp` does.

use core::ops::Range;
use core::sync::atomic::AtomicU32;
use std::vec::Vec;

use ams_results::{Error, Result, svc};
use ams_svc::Handle;
use ams_svc::ipc::{
    Descriptor, MapAliasAttribute, MapAliasDescriptor, MessageBuffer, MessageHeader, MessageLayout,
    PointerDescriptor, ReceiveListCountType, ReceiveListEntry, SpecialHeader,
};

use super::PROCESS_ID;
use super::address::{descriptor_address, descriptor_pointer};
use super::kernel::Kernel;
use super::memory::{Allocation, PAGE_SIZE};
use super::session::Request;

/// A message buffer. It stays valid until the request that it is for is done.
#[derive(Clone, Copy, Debug)]
pub struct Message {
    /// The exposed address of the words.
    address: usize,
    /// The size in words.
    size: usize,
}

impl Message {
    /// Returns the buffer in the thread-local region of the current thread. The thread waits while
    /// the message is in use.
    pub fn of_current_thread() -> Self {
        crate::with_thread_local_region(|region| Self {
            address: region.message_buffer.as_ptr().expose_provenance(),
            size: region.message_buffer.len(),
        })
    }

    /// Takes a page-aligned buffer.
    ///
    /// # Safety
    ///
    /// The buffer must stay valid and otherwise unused until the request is done.
    pub unsafe fn from_user_memory(address: *mut u8, size: usize) -> Result<Self> {
        let address = address.expose_provenance();
        super::memory::check(address, size)?;
        Ok(Self {
            address,
            size: size / 4,
        })
    }

    pub fn buffer<'a>(self) -> MessageBuffer<'a> {
        let words = core::ptr::with_exposed_provenance::<AtomicU32>(self.address);
        // SAFETY: The buffer is valid while the request is not done, and nothing keeps the result
        // for longer.
        MessageBuffer::new(unsafe { core::slice::from_raw_parts(words, self.size) })
    }

    /// Returns the address for descriptors.
    fn descriptor_address(self) -> u64 {
        descriptor_address(core::ptr::slice_from_raw_parts(
            core::ptr::with_exposed_provenance(self.address),
            self.size * 4,
        ))
    }
}

/// A message that was checked against the size of its buffer.
struct Parsed<'a> {
    buffer: MessageBuffer<'a>,
    header: MessageHeader,
    special: SpecialHeader,
    layout: MessageLayout,
}

impl<'a> Parsed<'a> {
    fn new(message: Message) -> Result<Self> {
        let buffer = message.buffer();
        let header = buffer.header();
        let special = buffer.special_header(header);
        let layout = MessageLayout::new(header, special);
        if layout.words() > message.size {
            return Err(svc::INVALID_COMBINATION);
        }
        Ok(Self {
            buffer,
            header,
            special,
            layout,
        })
    }

    /// Returns the size without the receive list.
    fn end_of_data(&self) -> usize {
        self.layout.raw_data() + self.header.raw_count()
    }

    /// Checks that this message can take the data of another one.
    fn check_room_for(&self, source: &Parsed<'_>) -> Result {
        if self.header.receive_list_offset() != 0 && self.layout.receive_list() < self.end_of_data()
        {
            return Err(svc::INVALID_COMBINATION);
        }
        if self.buffer.words().len() < source.end_of_data() {
            return Err(svc::MESSAGE_TOO_LARGE);
        }
        Ok(())
    }
}

/// Where the receiver wants the data of pointer descriptors.
struct ReceiveList {
    kind: ReceiveListCountType,
    /// The addresses of the buffers.
    entries: Vec<Range<u64>>,
    /// How much of the only buffer is in use.
    used: u64,
}

impl ReceiveList {
    /// Reads the list before the message overwrites it.
    fn new(receiver: Message, parsed: &Parsed<'_>, message_words: usize) -> Self {
        let kind = parsed.header.receive_list_count();
        let entry = |index| {
            let offset = parsed.layout.receive_list() + index * ReceiveListEntry::WORDS;
            let entry: ReceiveListEntry = parsed.buffer.get(offset);
            entry.address()..entry.address() + entry.size() as u64
        };
        let entries = match kind {
            ReceiveListCountType::TO_MESSAGE_BUFFER => {
                let start = receiver.descriptor_address();
                let used = message_words as u64 * 4;
                let buffer = start + used..start + receiver.size as u64 * 4;
                core::iter::once(buffer).collect()
            }
            _ => (0..kind.entries()).map(entry).collect(),
        };
        Self {
            kind,
            entries,
            used: 0,
        }
    }

    /// Returns where the data goes, or `None` if there is no room for it.
    fn allocate(&mut self, size: usize, index: usize) -> Option<u64> {
        const ALIGNMENT: u64 = 0x10;

        let is_index = self.kind.0 > ReceiveListCountType::COUNT_OFFSET;
        let buffer = self.entries.get(if is_index { index } else { 0 })?;
        let address = match is_index {
            true => buffer.start,
            false => (buffer.start + self.used).next_multiple_of(ALIGNMENT),
        };
        let end = address + size as u64;
        if end > buffer.end {
            return None;
        }
        self.used = end - buffer.start;
        Some(address)
    }
}

/// A buffer of a client that the server sees at another address while it handles the request.
///
/// The kernel maps the pages of the client. Here the server gets a copy, which is written back with
/// the reply.
pub struct Mapping {
    client: u64,
    server: u64,
    size: usize,
    is_writable: bool,
    /// Holds the memory of the server.
    _memory: Allocation,
}

impl Mapping {
    /// # Safety
    ///
    /// The memory of the client must be valid until the request is done.
    unsafe fn new(client: u64, size: usize, is_sent: bool, is_writable: bool) -> Self {
        let offset = client as usize % PAGE_SIZE;
        let memory = Allocation::new((offset + size).next_multiple_of(PAGE_SIZE), PAGE_SIZE);
        let start = descriptor_address(memory.as_slice());
        // Pages that are not completely part of the buffer are empty, if the server only writes.
        let range = match is_sent {
            true => offset..offset + size,
            false => offset.next_multiple_of(PAGE_SIZE)..(offset + size) / PAGE_SIZE * PAGE_SIZE,
        };
        if !range.is_empty() {
            let from = client - offset as u64 + range.start as u64;
            // SAFETY: The range is part of both buffers.
            unsafe { copy(from, start + range.start as u64, range.len()) };
        }
        Self {
            client,
            server: start + offset as u64,
            size,
            is_writable,
            _memory: memory,
        }
    }

    fn write_back(&self) {
        if self.is_writable {
            // SAFETY: The client gave this memory to the server, and the request is not done.
            unsafe { copy(self.server, self.client, self.size) };
        }
    }
}

/// Copies between addresses from descriptors.
///
/// # Safety
///
/// Both ranges must be valid, for reads and writes.
unsafe fn copy(from: u64, to: u64, size: usize) {
    let (from, to) = (descriptor_pointer(from), descriptor_pointer(to));
    // SAFETY: The caller upholds the contract.
    unsafe { core::ptr::copy(from, to, size) };
}

pub struct ReceiveError {
    pub error: Error,
    /// Whether the message overwrote the receive list, so that the server cannot just try again.
    pub is_receive_list_broken: bool,
}

/// Copies the data of the pointer descriptors, and the descriptors with their new addresses.
fn copy_pointers(
    offset: &mut usize,
    source: &Parsed<'_>,
    target: MessageBuffer<'_>,
    list: &mut ReceiveList,
) -> Result {
    for _ in 0..source.header.pointer_count() {
        let index = *offset;
        *offset += PointerDescriptor::WORDS;
        let descriptor: PointerDescriptor = source.buffer.get(index);
        let size = descriptor.size();
        let mut address = 0;
        if size > 0 {
            address = list
                .allocate(size, descriptor.index())
                .ok_or(svc::OUT_OF_RESOURCE)?;
            // SAFETY: Who sends a message vouches for the memory in its descriptors, and who
            // receives one for its receive list.
            unsafe { copy(descriptor.address(), address, size) };
        }
        let descriptor = PointerDescriptor::new(address, size, descriptor.index());
        target.set(index, descriptor);
    }
    Ok(())
}

fn copy_raw_data(offset: usize, source: &Parsed<'_>, target: MessageBuffer<'_>) {
    for index in offset..offset + source.header.raw_count() {
        target.set_u32(index, source.buffer.get_u32(index));
    }
}

impl Kernel {
    /// Copies the process ID and the handles, and returns the offset behind them. The rest of the
    /// handles becomes invalid after an error.
    fn copy_special_data(
        &mut self,
        thread: u32,
        source: &Parsed<'_>,
        target: MessageBuffer<'_>,
    ) -> (usize, Result) {
        // Requests to replaced services pass on the ID of the original client.
        const PASS_THROUGH_MASK: u64 = 0xFFFF << 48;
        const PASS_THROUGH: u64 = 0xFFFE << 48;

        let special = source.special;
        let mut offset = target.set_special_header(special);
        if special.has_process_id() {
            let id = source.buffer.get_u64(offset);
            let id = match id & PASS_THROUGH_MASK {
                PASS_THROUGH => id & !PASS_THROUGH_MASK,
                _ => PROCESS_ID,
            };
            offset = target.set_u64(offset, id);
        }
        let mut result = Ok(());
        let copies = special.copy_handle_count();
        for index in 0..copies + special.move_handle_count() {
            let handle = source.buffer.handle(offset);
            let mut new_handle = Handle::INVALID;
            if handle != Handle::INVALID {
                let is_moved = index >= copies;
                if result.is_ok() {
                    match self.object_of(thread, handle) {
                        // The pseudo handles stay with their thread.
                        Ok(_) if is_moved && handle.is_pseudo() => {
                            result = Err(svc::INVALID_HANDLE)
                        }
                        Ok(object) => new_handle = Handle(self.add_handle(object)),
                        Err(error) => result = Err(error),
                    }
                }
                if is_moved {
                    // It is gone even after an error.
                    let _ = self.close(handle);
                }
            }
            offset = target.set_handle(offset, new_handle);
        }
        (offset, result)
    }

    /// Closes the handles in a message that could not be delivered.
    fn clear_special_data(&mut self, message: Message) {
        let Ok(parsed) = Parsed::new(message) else {
            return;
        };
        let mut offset = parsed.layout.special_data();
        if parsed.special.has_process_id() {
            offset = parsed.buffer.set_u64(offset, 0);
        }
        for offset in offset..parsed.layout.pointer_descriptors() {
            let _ = self.close(parsed.buffer.handle(offset));
            parsed.buffer.set_handle(offset, Handle::INVALID);
        }
    }

    /// Closes the handles that a reply would have moved to the client.
    pub fn close_moved_handles(&mut self, server: Message) -> Result {
        let parsed = Parsed::new(server)?;
        let end = parsed.layout.pointer_descriptors();
        for offset in end - parsed.special.move_handle_count()..end {
            let _ = self.close(parsed.buffer.handle(offset));
        }
        Ok(())
    }

    /// Copies a request to the server, which is the running thread.
    pub fn receive_message(
        &mut self,
        request: &mut Request,
        server: Message,
    ) -> Result<(), ReceiveError> {
        let intact = |error| ReceiveError {
            error,
            is_receive_list_broken: false,
        };
        let target = Parsed::new(server).map_err(intact)?;
        let source = Parsed::new(request.message).map_err(intact)?;
        target.check_room_for(&source).map_err(intact)?;
        if source.special.move_handle_count() != 0 {
            return Err(intact(svc::INVALID_COMBINATION));
        }

        let mut list = ReceiveList::new(server, &target, source.end_of_data());
        let mut offset = target.buffer.set_header(source.header);
        let mut result = Ok(());
        if source.header.has_special_header() {
            (offset, result) = self.copy_special_data(request.client, &source, target.buffer);
        }
        let result = result
            .and_then(|()| copy_pointers(&mut offset, &source, target.buffer, &mut list))
            .and_then(|()| request.map_buffers(&mut offset, &source, target.buffer));
        let Err(error) = result else {
            copy_raw_data(offset, &source, target.buffer);
            return Ok(());
        };

        request.mappings.clear();
        if source.header.has_special_header() {
            self.clear_special_data(server);
        }
        let is_receive_list_broken = offset > target.layout.receive_list();
        if !is_receive_list_broken {
            target.buffer.set_header(target.header);
            target.buffer.set_special_header(target.special);
        }
        Err(ReceiveError {
            error,
            is_receive_list_broken,
        })
    }

    /// Copies a reply to the client. The server is the running thread.
    pub fn send_message(&mut self, request: &Request, server: Message) -> Result {
        let check = || {
            let source = Parsed::new(server)?;
            let target = Parsed::new(request.message)?;
            target.check_room_for(&source)?;
            match source.header.map_alias_count() {
                0 => Ok((source, target)),
                _ => Err(svc::INVALID_COMBINATION),
            }
        };
        let (source, target) = match check() {
            Ok(messages) => messages,
            Err(error) => {
                let _ = self.close_moved_handles(server);
                return Err(error);
            }
        };

        let mut list = ReceiveList::new(request.message, &target, source.end_of_data());
        for mapping in &request.mappings {
            mapping.write_back();
        }
        let mut offset = target.buffer.set_header(source.header);
        let mut result = Ok(());
        if source.header.has_special_header() {
            (offset, result) = self.copy_special_data(self.running(), &source, target.buffer);
        }
        result =
            result.and_then(|()| copy_pointers(&mut offset, &source, target.buffer, &mut list));
        match result {
            Ok(()) => copy_raw_data(offset, &source, target.buffer),
            Err(_) if source.header.has_special_header() => {
                self.clear_special_data(request.message);
            }
            Err(_) => {}
        }
        result
    }
}

impl Request {
    /// Makes the memory in the map alias descriptors visible to the server.
    fn map_buffers(
        &mut self,
        offset: &mut usize,
        source: &Parsed<'_>,
        target: MessageBuffer<'_>,
    ) -> Result {
        let header = source.header;
        for position in 0..header.map_alias_count() {
            let index = *offset;
            *offset += MapAliasDescriptor::WORDS;
            let descriptor: MapAliasDescriptor = source.buffer.get(index);
            let attribute = descriptor.attribute();
            if !matches!(
                attribute,
                MapAliasAttribute::IPC
                    | MapAliasAttribute::NON_SECURE_IPC
                    | MapAliasAttribute::NON_DEVICE_IPC
            ) {
                return Err(svc::INVALID_COMBINATION);
            }
            let is_writable = position >= header.send_count();
            let is_sent = !is_writable || position >= header.send_count() + header.receive_count();
            let size = descriptor.size();
            let mut address = 0;
            if size > 0 {
                // SAFETY: Who sends a message vouches for the memory in its descriptors.
                let mapping = unsafe {
                    Mapping::new(descriptor.address(), size as usize, is_sent, is_writable)
                };
                address = mapping.server;
                self.mappings.push(mapping);
            }
            target.set(index, MapAliasDescriptor::new(address, size, attribute));
        }
        Ok(())
    }
}
