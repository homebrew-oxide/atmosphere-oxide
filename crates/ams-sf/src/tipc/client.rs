// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::{Error, Result, tipc};
use ams_svc::Handle;
use ams_svc::ipc::{MapAliasDescriptor, MessageBuffer, MessageCounts, SpecialHeader};
use ams_svc_user::{OwnedHandle, descriptor_address};

use super::{CLOSE_SESSION, FIRST_COMMAND};
use crate::argument::{ObjectId, Parameters, Response};
use crate::client::{Connection, NewObject, transact};
use crate::layout::Layout;
use crate::message::Message;

/// A session for TIPC. It tells the server when it closes.
#[derive(Debug)]
pub struct TipcSession {
    handle: OwnedHandle,
}

impl TipcSession {
    pub const fn new(handle: OwnedHandle) -> Self {
        Self { handle }
    }
}

impl Drop for TipcSession {
    fn drop(&mut self) {
        let write = |message: MessageBuffer<'_>| {
            let counts = MessageCounts::default();
            Message::build(message, CLOSE_SESSION, counts, SpecialHeader::NONE);
        };
        // The handle closes either way.
        // SAFETY: The request has no descriptors and no handles.
        #[allow(unsafe_code)]
        let _ = unsafe { transact(self.handle.raw(), write, |_| Ok(())) };
    }
}

impl Connection for TipcSession {
    type Object = Self;

    fn session(&self) -> Handle {
        self.handle.raw()
    }

    fn object_id(&self) -> Option<ObjectId> {
        None
    }

    fn pointer_buffer_size(&self) -> u16 {
        0
    }

    fn object(&self, _object: NewObject) -> Option<Self> {
        None
    }
}

/// Sends a command and returns the parts of the reply.
#[doc(hidden)]
pub fn send<C: Connection>(
    connection: &C,
    command_id: u32,
    layout: &Layout,
    request: Parameters<'_>,
) -> Result<Response<C::Object>> {
    for (kind, buffer) in layout.buffers().iter().zip(&request.buffers) {
        // A layout for other parameters could let the server write to memory that is only borrowed.
        assert!(buffer.is_output || !kind.is_output || buffer.size == 0);
    }
    let tag = command_id as u16 + FIRST_COMMAND;
    let mut response = Response::new();
    // SAFETY: The parameters borrow the buffers until the reply is there, mutably if the server
    // writes them.
    #[allow(unsafe_code)]
    unsafe {
        transact(
            connection.session(),
            |message| write_request(message, tag, layout, request),
            |message| read_reply(message, tag, layout, &mut response),
        )
    }?;
    Ok(response)
}

fn write_request(buffer: MessageBuffer<'_>, tag: u16, layout: &Layout, request: Parameters<'_>) {
    let message = Message::build(buffer, tag, layout.tipc_counts(), layout.request_special());
    let counts = &layout.request;
    if layout.takes_process_id {
        // The kernel puts the process ID there.
        buffer.set_u64(message.layout.special_data(), 0);
    }
    for (index, &handle) in request.copy_handles[..counts.copy_handles]
        .iter()
        .enumerate()
    {
        buffer.set_handle(message.copy_handle(index), handle);
    }
    let (mut sends, mut receives) = (0, 0);
    for (kind, memory) in layout.buffers().iter().zip(&request.buffers) {
        let bytes = core::ptr::slice_from_raw_parts(memory.pointer, memory.size);
        let descriptor = MapAliasDescriptor::new(
            descriptor_address(bytes),
            memory.size as u64,
            kind.attribute,
        );
        let (index, count) = match kind.is_output {
            true => (message.receive(receives), &mut receives),
            false => (message.send(sends), &mut sends),
        };
        buffer.set(index, descriptor);
        *count += 1;
    }
    message.write_raw(message.layout.raw_data(), &request.raw, layout.input_size);
}

fn read_reply(
    buffer: MessageBuffer<'_>,
    tag: u16,
    layout: &Layout,
    response: &mut Response<impl Sized>,
) -> Result {
    // SAFETY: The message is a reply from the kernel, and nothing else has its handles.
    #[allow(unsafe_code)]
    let message = unsafe { Message::from_kernel(buffer) }?;
    let copy_count = message.special.copy_handle_count();
    // SAFETY: As above.
    #[allow(unsafe_code)]
    let handles = unsafe { message.take_handles() };
    for (index, handle) in handles.enumerate() {
        let slot = match index.checked_sub(copy_count) {
            None => response.copy_handles.get_mut(index),
            Some(index) => response.move_handles.get_mut(index),
        };
        // A handle that the command does not have closes here.
        if let Some(slot) = slot {
            *slot = handle;
        }
    }
    let raw = message.layout.raw_data();
    if message.header.tag() != tag || message.header.raw_count() == 0 {
        return Err(tipc::INVALID_MESSAGE_FORMAT);
    }
    Error::check(buffer.get_u32(raw))?;
    if message.header.raw_count() * 4 < 4 + layout.output_size {
        return Err(tipc::INVALID_MESSAGE_FORMAT);
    }
    response.raw = message.read_raw(raw + 1, layout.output_size);
    Ok(())
}
