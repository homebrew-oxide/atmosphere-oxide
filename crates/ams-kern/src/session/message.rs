// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Copies messages between processes.
//!
//! Both processes can change their messages at any time. So each part is read
//! once, and only the copy is checked and used. The headers decide where the parts
//! are. When they are checked, every part is inside of its buffer.

use core::array;
use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::Relaxed;

use ams_kern_base::slab::KRef;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::{Attribute, Permission, State};
use ams_kern_memory::tables::{Expected, ProcessPageTable};
use ams_results::{Error, Result, svc};
use ams_svc::ipc::{
    Descriptor, MapAliasAttribute, MapAliasDescriptor, MessageBuffer, MessageHeader, MessageLayout,
    PointerDescriptor, ReceiveListCountType, ReceiveListEntry, SpecialHeader,
};
use ams_svc::{Handle, ThreadLocalRegion};

use super::mappings::{Mapping, Mappings};
use crate::memory;
use crate::object::KernelObject;
use crate::process::Process;
use crate::thread::Thread;

const WORD_SIZE: usize = size_of::<u32>();
const WORDS_PER_PAGE: usize = PAGE_SIZE / WORD_SIZE;

#[doc(alias = "PointerTransferBufferAlignment")]
const POINTER_ALIGNMENT: usize = 0x10;

/// Memory that the sender of a message can read, like a thread local region.
const READABLE: Expected =
    Expected::flags(State::LINEAR_MAPPED).permission(Permission::USER_READ, Permission::USER_READ);
/// Memory that the receiver of a message can write.
const WRITABLE: Expected = Expected::flags(State::LINEAR_MAPPED)
    .permission(Permission::USER_READ_WRITE, Permission::USER_READ_WRITE);

/// A [`UserBuffer`], which its process can only read or write without the kernel
/// when the message is complete.
const LOCKED_READABLE: Expected = locked(Permission::KERNEL_READ);
const LOCKED_WRITABLE: Expected = locked(Permission::KERNEL_READ_WRITE);

const fn locked(permission: Permission) -> Expected {
    let permission = permission.union(Permission::NOT_MAPPED);
    Expected::flags(State::REFERENCE_COUNTED).permission(permission, permission)
}

const fn with_lock(expected: Expected) -> Expected {
    expected.attribute(Attribute::LOCKED, Attribute::LOCKED)
}

/// A buffer for messages that a process has chosen instead of the one in its
/// thread local region. It is locked, so its pages stay where they are.
#[derive(Clone, Copy, Debug)]
pub struct UserBuffer {
    address: ProcessAddress,
    size: usize,
    /// The first page. The others can be anywhere.
    page: PhysicalAddress,
}

impl UserBuffer {
    /// Locks memory of a process. The address and the size must be multiples of
    /// [`PAGE_SIZE`].
    #[doc(alias = "LockForIpcUserBuffer")]
    pub fn lock(process: &Process, address: ProcessAddress, size: usize) -> Result<Self> {
        let page = process.page_table().lock_for_message(address, size)?;
        Ok(Self {
            address,
            size,
            page,
        })
    }

    #[doc(alias = "UnlockForIpcUserBuffer")]
    pub fn unlock(self, process: &Process) -> Result {
        process
            .page_table()
            .unlock_for_message(self.address, self.size)
    }

    /// Returns the first page. This is enough for all parts of a message but the
    /// raw data and the receive list.
    pub(super) fn message(&self) -> MessageBuffer<'static> {
        MessageBuffer::new(memory::get().linear().words(self.page, WORDS_PER_PAGE))
    }
}

/// The client or the server with its buffer for messages.
pub(super) struct Party<'a> {
    process: &'a KRef<Process>,
    thread: &'a KRef<Thread>,
    /// The buffer or its first page.
    message: MessageBuffer<'a>,
    address: ProcessAddress,
    /// The size of the whole buffer in words.
    len: usize,
    is_user: bool,
}

impl<'a> Party<'a> {
    pub fn new(thread: &'a KRef<Thread>, buffer: Option<&UserBuffer>) -> Self {
        let process = thread.process().expect("only processes send messages");
        match buffer {
            Some(buffer) => Self {
                process,
                thread,
                message: buffer.message(),
                address: buffer.address,
                len: buffer.size / WORD_SIZE,
                is_user: true,
            },
            None => {
                let control = thread.control();
                let region = control.user_region().expect("the thread has a region");
                Self {
                    process,
                    thread,
                    message: region.message_buffer(),
                    address: control.user_region_address(),
                    len: ThreadLocalRegion::MESSAGE_BUFFER_SIZE / WORD_SIZE,
                    is_user: false,
                }
            }
        }
    }

    fn table(&self) -> &ProcessPageTable {
        self.process.page_table()
    }

    /// Returns the address of a word of the message.
    fn at(&self, index: usize) -> ProcessAddress {
        self.address + index * WORD_SIZE
    }

    fn headers(&self) -> Headers {
        let header = self.message.header();
        let special = self.message.special_header(header);
        Headers {
            header,
            special,
            layout: MessageLayout::new(header, special),
        }
    }

    /// Returns the object for a handle in a message. Only copied handles can be the
    /// ones that mean the current thread or process.
    #[doc(alias = "GetObjectForIpc")]
    fn object_to_send(&self, handle: Handle, is_moved: bool) -> Result<KernelObject> {
        match handle {
            Handle::CURRENT_PROCESS if !is_moved => Ok(KernelObject::Process(self.process.clone())),
            Handle::CURRENT_THREAD if !is_moved => Ok(KernelObject::Thread(self.thread.clone())),
            _ => self.process.get_for_message(handle),
        }
    }

    /// Closes the handles that a message would have moved to the other process.
    #[doc(alias = "CleanupServerHandles")]
    pub fn close_moved_handles(&self) -> Result {
        let Headers {
            special, layout, ..
        } = self.headers();
        if layout.words() > self.len {
            return Err(svc::INVALID_COMBINATION);
        }
        let first = layout.pointer_descriptors() - special.move_handle_count();
        for index in first..layout.pointer_descriptors() {
            let _ = self.process.remove_handle(self.message.handle(index));
        }
        Ok(())
    }

    /// Closes the handles that this process got with a message, because the rest
    /// of the message did not arrive.
    #[doc(alias = "CleanupSpecialData")]
    fn close_received_handles(&self) {
        let Headers {
            special, layout, ..
        } = self.headers();
        if layout.words() > self.len {
            return;
        }
        let mut index = self.message.set_special_header(special);
        if special.has_process_id() {
            index = self.message.set_u64(index, 0);
        }
        for index in index..layout.pointer_descriptors() {
            let handle = self.message.handle(index);
            if handle != Handle::INVALID {
                let _ = self.process.remove_handle(handle);
            }
            self.message.set_handle(index, Handle::INVALID);
        }
    }
}

/// The start of a message.
#[derive(Clone, Copy)]
struct Headers {
    header: MessageHeader,
    special: SpecialHeader,
    layout: MessageLayout,
}

impl Headers {
    /// Returns the end of the message without the receive list.
    fn end(&self) -> usize {
        self.layout.raw_data() + self.header.raw_count()
    }
}

/// Where the receiver wants the data of pointer descriptors.
enum ReceiveList {
    None,
    /// One after the other in a range.
    Range {
        next: ProcessAddress,
        end: ProcessAddress,
    },
    /// The descriptor has the index of the entry.
    Entries([ReceiveListEntry; Self::MAX_ENTRIES], usize),
}

impl ReceiveList {
    const MAX_ENTRIES: usize = ReceiveListCountType::COUNT_MAX as usize;

    /// Reads the list from the buffer in which `to` waits for a message. With
    /// [`ReceiveListCountType::TO_MESSAGE_BUFFER`], the data goes behind the
    /// message, which ends at `end`.
    #[inline(never)]
    fn read(to: &Party<'_>, prepared: &Headers, end: usize) -> Result<Self> {
        let count = prepared.header.receive_list_count();
        match count {
            ReceiveListCountType::NONE => return Ok(Self::None),
            ReceiveListCountType::TO_MESSAGE_BUFFER => {
                return Ok(Self::Range {
                    next: to.at(end),
                    end: to.at(to.len),
                });
            }
            _ => {}
        }
        let first = prepared.layout.receive_list();
        let copy = [const { AtomicU32::new(0) }; Self::MAX_ENTRIES * ReceiveListEntry::WORDS];
        let (words, first) = if to.is_user {
            // The list can be in more than one page.
            let words = &copy[..count.entries() * ReceiveListEntry::WORDS];
            to.table()
                .copy_to_kernel(words, to.at(first), &with_lock(LOCKED_READABLE))?;
            (MessageBuffer::new(words), 0)
        } else {
            (to.message, first)
        };
        let entries = array::from_fn(|index| {
            if index < count.entries() {
                words.get(first + index * ReceiveListEntry::WORDS)
            } else {
                ReceiveListEntry::default()
            }
        });
        if count != ReceiveListCountType::TO_SINGLE_BUFFER {
            return Ok(Self::Entries(entries, count.entries()));
        }
        let start = ProcessAddress::new(entries[0].address());
        Ok(Self::Range {
            next: start,
            end: start + entries[0].size(),
        })
    }

    /// Returns where to put `size` bytes.
    #[doc(alias = "GetBuffer")]
    fn take(&mut self, size: usize, index: usize) -> Result<ProcessAddress> {
        match self {
            Self::None => None,
            Self::Range { next, end } => {
                let start = next.align_up(POINTER_ALIGNMENT);
                let new = start.checked_add(size).filter(|new| new <= end);
                new.map(|new| {
                    *next = new;
                    start
                })
            }
            Self::Entries(entries, count) => (entries[..*count].get(index))
                .filter(|entry| entry.size() >= size)
                .map(|entry| ProcessAddress::new(entry.address())),
        }
        .filter(|address| !address.is_null())
        .ok_or(svc::OUT_OF_RESOURCE)
    }
}

/// Returns the process ID for the receiver.
fn sent_process_id(process: &Process, value: u64) -> u64 {
    // This is an addition to the official kernel, for processes that forward the
    // messages of others.
    const PASS_THROUGH_MASK: u64 = 0xFFFF << 48;
    const PASS_THROUGH: u64 = 0xFFFE << 48;
    if value & PASS_THROUGH_MASK == PASS_THROUGH {
        value & !PASS_THROUGH_MASK
    } else {
        process.id()
    }
}

/// A message on its way.
struct Transfer<'a> {
    from: &'a Party<'a>,
    to: &'a Party<'a>,
    sent: Headers,
    /// What the receiver has put in its buffer.
    prepared: Headers,
    list: ReceiveList,
    /// How much of the buffer of the receiver is overwritten.
    written: usize,
}

impl<'a> Transfer<'a> {
    #[inline(never)]
    fn new(from: &'a Party<'a>, to: &'a Party<'a>) -> Result<Self> {
        let (sent, prepared) = (from.headers(), to.headers());
        let list_offset = prepared.header.receive_list_offset();
        if prepared.layout.words() > to.len
            || sent.layout.words() > from.len
            || list_offset != 0 && list_offset < prepared.end()
        {
            return Err(svc::INVALID_COMBINATION);
        }
        if sent.end() > to.len {
            return Err(svc::MESSAGE_TOO_LARGE);
        }
        // With an offset for the receive list, a message can be longer than its
        // layout. Raw data behind the buffer is copied with the rights of the
        // sender, but the descriptors are read directly.
        if sent.layout.raw_data() > from.len {
            return Err(svc::INVALID_COMBINATION);
        }
        Ok(Self {
            from,
            to,
            sent,
            prepared,
            list: ReceiveList::read(to, &prepared, sent.end())?,
            written: 0,
        })
    }

    /// Returns whether the data of pointer descriptors goes to a locked buffer.
    fn is_data_in_locked_buffer(&self) -> bool {
        let count = self.prepared.header.receive_list_count();
        self.to.is_user && count == ReceiveListCountType::TO_MESSAGE_BUFFER
    }

    /// Copies the process ID and the handles. The sender loses the handles that it
    /// moves, even if this fails.
    #[doc(alias = "ProcessMessageSpecialData")]
    fn copy_special_data(&mut self) -> Result {
        let Self { from, to, sent, .. } = *self;
        let special = sent.special;
        self.written = sent.layout.pointer_descriptors();

        let mut index = to.message.set_special_header(special);
        if special.has_process_id() {
            let id = sent_process_id(from.process, from.message.get_u64(index));
            index = to.message.set_u64(index, id);
        }
        let mut result = Ok(());
        for position in 0..special.copy_handle_count() + special.move_handle_count() {
            let is_moved = position >= special.copy_handle_count();
            let handle = from.message.handle(index);
            let mut copy = Handle::INVALID;
            let mut is_known = true;
            if handle != Handle::INVALID && result.is_ok() {
                result = from
                    .object_to_send(handle, is_moved)
                    .inspect_err(|_| is_known = false)
                    .and_then(|object| to.process.add_handle(object))
                    .map(|handle| copy = handle);
            }
            if is_moved && is_known {
                let _ = from.process.remove_handle(handle);
            }
            index = to.message.set_handle(index, copy);
        }
        result
    }

    /// Calls `copy` with the target, the source and the size of the data of each
    /// pointer descriptor.
    #[doc(alias = "ProcessReceiveMessagePointerDescriptors")]
    #[doc(alias = "ProcessSendMessagePointerDescriptors")]
    fn copy_pointers(
        &mut self,
        copy: impl Fn(ProcessAddress, ProcessAddress, usize) -> Result,
    ) -> Result {
        let mut index = self.sent.layout.pointer_descriptors();
        for _ in 0..self.sent.header.pointer_count() {
            self.written = index + PointerDescriptor::WORDS;
            let sent: PointerDescriptor = self.from.message.get(index);
            let mut target = ProcessAddress::NULL;
            if sent.size() > 0 {
                target = self.list.take(sent.size(), sent.index())?;
                copy(target, ProcessAddress::new(sent.address()), sent.size())?;
            }
            let received = PointerDescriptor::new(target.get(), sent.size(), sent.index());
            index = self.to.message.set(index, received);
        }
        Ok(())
    }

    /// Maps the buffers of the client into the server.
    #[doc(alias = "ProcessReceiveMessageMapAliasDescriptors")]
    fn map_buffers(&mut self, mappings: &mut Mappings) -> Result {
        let (client, server) = (self.from.table(), self.to.table());
        let num_sends = self.sent.header.send_count();
        let receives = num_sends..num_sends + self.sent.header.receive_count();
        let mut index = self.sent.layout.map_alias_descriptors();
        for position in 0..self.sent.header.map_alias_count() {
            self.written = index + MapAliasDescriptor::WORDS;
            let sent: MapAliasDescriptor = self.from.message.get(index);
            let address = ProcessAddress::new(sent.address());
            let size = sent.size() as usize;
            let state = match sent.attribute() {
                MapAliasAttribute::IPC => State::IPC,
                MapAliasAttribute::NON_SECURE_IPC => State::NON_SECURE_IPC,
                MapAliasAttribute::NON_DEVICE_IPC => State::NON_DEVICE_IPC,
                _ => return Err(svc::INVALID_COMBINATION),
            };
            let mut target = ProcessAddress::NULL;
            if size > 0 {
                let is_read_only = position < num_sends;
                let permission = if is_read_only {
                    Permission::USER_READ
                } else {
                    Permission::USER_READ_WRITE
                };
                let has_content = !receives.contains(&position);
                target =
                    server.borrow_from(client, address, size, permission, state, has_content)?;
                let mapping = Mapping {
                    client: address,
                    server: target,
                    size,
                    state,
                };
                if let Err(error) = mappings.push(mapping, is_read_only) {
                    let _ = server.unmap_borrowed(target, size, state);
                    let _ = client.end_lend(address, size, state);
                    return Err(error);
                }
            }
            let received = MapAliasDescriptor::new(target.get(), size as u64, sent.attribute());
            index = self.to.message.set(index, received);
        }
        Ok(())
    }

    /// Returns where the raw data starts, where the next page or the data ends, and
    /// where the data ends.
    fn raw_data(&self) -> (usize, usize, usize) {
        let (start, end) = (self.sent.layout.raw_data(), self.sent.end());
        (start, end.min(WORDS_PER_PAGE), end)
    }

    /// Copies raw data between thread local regions.
    fn copy_words(&self) {
        let (start, _, end) = self.raw_data();
        let from = &self.from.message.words()[start..end];
        for (to, from) in self.to.message.words()[start..end].iter().zip(from) {
            to.store(from.load(Relaxed), Relaxed);
        }
    }

    /// Copies the raw data to the server, which is the current process.
    fn receive_raw_data(&mut self) -> Result {
        let (start, split, end) = self.raw_data();
        if start == end {
            return Ok(());
        }
        self.written = end;
        let (from, to) = (self.from, self.to);
        if !to.is_user {
            if !from.is_user {
                self.copy_words();
                return Ok(());
            }
            let size = (end - start) * WORD_SIZE;
            return (from.table()).copy_to_current(
                to.at(start),
                from.at(start),
                size,
                &LOCKED_READABLE,
            );
        }
        let expected = if from.is_user {
            LOCKED_READABLE
        } else {
            READABLE
        };
        let words = &to.message.words()[start..split];
        from.table()
            .copy_to_kernel(words, from.at(start), &expected)?;
        if split < end {
            let size = (end - split) * WORD_SIZE;
            from.table().copy_to_table(
                to.table(),
                to.at(split),
                from.at(split),
                size,
                &expected,
                Some(&with_lock(LOCKED_WRITABLE)),
            )?;
        }
        Ok(())
    }

    /// Copies the raw data to the client. The server is the current process.
    fn send_raw_data(&self) -> Result {
        let (start, split, end) = self.raw_data();
        if start == end {
            return Ok(());
        }
        let (from, to) = (self.from, self.to);
        if !from.is_user {
            if !to.is_user {
                self.copy_words();
                return Ok(());
            }
            let size = (end - start) * WORD_SIZE;
            return (to.table()).copy_from_current(
                to.at(start),
                from.at(start),
                size,
                &LOCKED_WRITABLE,
            );
        }
        let expected = if to.is_user {
            LOCKED_WRITABLE
        } else {
            WRITABLE
        };
        let words = &from.message.words()[start..split];
        to.table()
            .copy_from_kernel(to.at(start), words, &expected)?;
        if split < end {
            let size = (end - split) * WORD_SIZE;
            // Upstream takes the address of the server for one of the client here.
            from.table().copy_to_table(
                to.table(),
                to.at(split),
                from.at(split),
                size,
                &with_lock(LOCKED_READABLE),
                Some(&expected),
            )?;
        }
        Ok(())
    }

    fn receive(&mut self, mappings: &mut Mappings) -> Result {
        self.to.message.set_header(self.sent.header);
        self.copy_special_data()?;
        let (from, to) = (self.from.table(), self.to.table());
        if self.is_data_in_locked_buffer() {
            self.copy_pointers(|target, source, size| {
                from.copy_to_table(to, target, source, size, &READABLE, None)
            })?;
        } else {
            self.copy_pointers(|target, source, size| {
                from.copy_to_current(target, source, size, &READABLE)
            })?;
        }
        self.map_buffers(mappings)?;
        self.receive_raw_data()
    }

    fn reply(&mut self) -> Result {
        self.copy_special_data()?;
        let expected = if self.is_data_in_locked_buffer() {
            LOCKED_WRITABLE
        } else {
            WRITABLE
        };
        let to = self.to.table();
        self.copy_pointers(|target, source, size| {
            to.copy_from_current(target, source, size, &expected)
        })?;
        self.send_raw_data()
    }
}

/// Why a server did not get a message.
#[derive(Debug)]
pub(super) struct ReceiveError {
    /// The result for the client.
    pub error: Error,
    /// Whether the server has to prepare its buffer again.
    pub is_list_broken: bool,
}

impl From<Error> for ReceiveError {
    fn from(error: Error) -> Self {
        Self {
            error,
            is_list_broken: false,
        }
    }
}

/// Copies a request of `client` to `server`, which is the current process.
#[doc(alias = "ReceiveMessage")]
#[inline(never)]
pub(super) fn receive(
    client: &Party<'_>,
    server: &Party<'_>,
    mappings: &mut Mappings,
) -> Result<(), ReceiveError> {
    // This is large, so it does not move.
    let mut transfer = Transfer::new(client, server);
    let transfer = match &mut transfer {
        // A client can only copy handles.
        Ok(transfer) if transfer.sent.special.move_handle_count() != 0 => {
            return Err(svc::INVALID_COMBINATION.into());
        }
        Ok(transfer) => transfer,
        Err(error) => return Err((*error).into()),
    };
    transfer.receive(mappings).map_err(|error| {
        let prepared = &transfer.prepared;
        let _ = mappings.unmap(server.process, Some(client.process));
        if transfer.sent.header.has_special_header() {
            server.close_received_handles();
        }
        let is_list_broken = transfer.written > prepared.layout.receive_list();
        if !is_list_broken {
            server.message.set_header(prepared.header);
            server.message.set_special_header(prepared.special);
        }
        ReceiveError {
            error,
            is_list_broken,
        }
    })
}

/// Copies the parts of a buffer to the client that are not in pages of its own.
#[doc(alias = "ProcessSendMessageReceiveMapping")]
fn return_partial_pages(client: &ProcessPageTable, mapping: &Mapping) -> Result {
    let mut attributes = Attribute::LOCKED;
    let flag = match mapping.state {
        State::IPC => {
            attributes |= Attribute::DEVICE_SHARED;
            State::CAN_USE_IPC
        }
        State::NON_SECURE_IPC => State::CAN_USE_NON_SECURE_IPC,
        _ => State::CAN_USE_NON_DEVICE_IPC,
    };
    let expected = Expected::flags(flag)
        .permission(Permission::USER_READ_WRITE, Permission::USER_READ_WRITE)
        .attribute(attributes, Attribute::empty());

    let (start, end) = (mapping.client, mapping.client + mapping.size);
    let first_page = start.align_up(PAGE_SIZE);
    let last_page = end.align_down(PAGE_SIZE);
    if start != first_page {
        let size = mapping.size.min(first_page - start);
        client.copy_from_current(start, mapping.server, size, &expected)?;
    }
    let is_copied = start != first_page && start.align_down(PAGE_SIZE) == last_page;
    if last_page != end && !is_copied {
        let source = (mapping.server + mapping.size).align_down(PAGE_SIZE);
        client.copy_from_current(last_page, source, end - last_page, &expected)?;
    }
    Ok(())
}

/// Copies the reply of `server`, which is the current process, to `client`, and
/// ends the use of its buffers. `receiver` is the process that got the request.
#[doc(alias = "SendMessage")]
#[inline(never)]
pub(super) fn reply(
    server: &Party<'_>,
    client: &Party<'_>,
    receiver: &Process,
    mappings: &mut Mappings,
) -> Result {
    // This is large, so it does not move.
    let mut transfer = Transfer::new(server, client);
    let checked = transfer.as_mut().map_err(|error| *error);
    let checked = checked.and_then(|transfer| {
        if transfer.sent.header.map_alias_count() != 0 {
            return Err(svc::INVALID_COMBINATION);
        }
        for mapping in mappings.writable() {
            return_partial_pages(client.table(), mapping)?;
        }
        Ok(transfer)
    });
    let result = match checked {
        Ok(transfer) => {
            client.message.set_header(transfer.sent.header);
            transfer.reply().inspect_err(|_| {
                if transfer.sent.header.has_special_header() {
                    client.close_received_handles();
                }
            })
        }
        Err(error) => {
            let _ = server.close_moved_handles();
            Err(error)
        }
    };
    let unmapped = mappings.unmap(receiver, Some(client.process));
    result.and(unmapped)
}
