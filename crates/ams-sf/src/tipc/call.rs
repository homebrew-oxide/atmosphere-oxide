// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_results::{Error, Result, tipc};
use ams_svc::Handle;
use ams_svc::ipc::{MapAliasDescriptor, MessageCounts, SpecialHeader};
use ams_svc_user::{OwnedHandle, descriptor_pointer};

use super::FIRST_COMMAND;
use crate::argument::{Arguments, Outputs, Results};
use crate::buffer::RawBuffer;
use crate::handle::OutCopyHandle;
use crate::interface::{Command, Tipc};
use crate::layout::{Layout, MAX_HANDLES};
use crate::message::Message;
use crate::object::AnyObject;

/// A request that a server is working on.
#[derive(Debug)]
pub struct Call<'a> {
    message: Message<'a>,
    tag: u16,
    version: TargetFirmware,
    has_handles: bool,
    closing: [Option<OwnedHandle>; MAX_HANDLES],
}

/// Handles that must stay open until the client has the reply.
#[derive(Debug, Default)]
#[must_use]
pub(crate) struct Closing(#[allow(dead_code)] [Option<OwnedHandle>; MAX_HANDLES]);

impl<'a> Call<'a> {
    /// Runs a request and puts the reply into the message.
    ///
    /// An error means that there is no reply. The message must come from the kernel, which filled
    /// in the addresses of the buffers.
    pub(crate) fn process(message: Message<'a>, object: &AnyObject<Tipc>) -> Result<Closing> {
        let mut call = Self {
            message,
            tag: message.header.tag(),
            version: ams_os::target_firmware(),
            has_handles: true,
            closing: [const { None }; MAX_HANDLES],
        };
        let result = object.dispatch(&mut call);
        if call.has_handles {
            // SAFETY: The message still is the one from the kernel, and nothing took the handles.
            #[allow(unsafe_code)]
            unsafe { message.take_handles() }.for_each(drop);
        }
        result.map(|()| Closing(call.closing))
    }

    #[doc(hidden)]
    pub fn find<'t, I: ?Sized>(
        &self,
        commands: &'t [Command<I, Tipc>],
    ) -> Option<&'t Command<I, Tipc>> {
        let id = self.tag.checked_sub(FIRST_COMMAND)?;
        Command::find(commands, id.into(), self.version)
    }

    #[doc(hidden)]
    pub const fn unknown_command(&self) -> Error {
        tipc::INVALID_METHOD
    }

    /// Checks the request, runs a command and writes the reply.
    ///
    /// The outer result of `command` is about the arguments. Without them there is no reply.
    #[doc(hidden)]
    pub fn run<O: Outputs>(
        &mut self,
        layout: &Layout,
        command: impl FnOnce(&Arguments, &Layout) -> Result<Result<O>>,
    ) -> Result {
        let mut arguments = Arguments::new();
        self.receive(layout, &mut arguments)?;
        match command(&arguments, layout)? {
            Err(error) if tipc::REQUEST_DEFERRED == error => return Err(error),
            result => self.reply(layout, result),
        }
        Ok(())
    }

    /// Fills in the arguments if the request looks exactly like one for the command.
    fn receive(&mut self, layout: &Layout, arguments: &mut Arguments) -> Result {
        let message = self.message;
        let expected = Message::headers(self.tag, layout.tipc_counts(), layout.request_special());
        if (message.header, message.special) != expected {
            return Err(tipc::INVALID_MESSAGE_FORMAT);
        }

        let (mut sends, mut receives) = (0, 0);
        for (buffer, kind) in arguments.buffers.iter_mut().zip(layout.buffers()) {
            let (index, count) = match kind.is_output {
                true => (message.receive(receives), &mut receives),
                false => (message.send(sends), &mut sends),
            };
            *count += 1;
            // No command limits the kind of memory, so upstream does not look at the attribute.
            let descriptor: MapAliasDescriptor = message.buffer.get(index);
            *buffer = RawBuffer {
                pointer: descriptor_pointer(descriptor.address()),
                size: descriptor.size() as usize,
                is_mapped: true,
                is_output: kind.is_output,
            };
        }
        arguments.process_id = message.process_id().unwrap_or(0);
        self.has_handles = false;
        // SAFETY: The message still is the one from the kernel, and nothing took the handles.
        #[allow(unsafe_code)]
        let handles = unsafe { message.take_handles() };
        for (slot, handle) in arguments.copy_handles.iter().zip(handles) {
            slot.set(handle);
        }
        let raw_data = message.layout.raw_data();
        message.read_raw(raw_data, &mut arguments.raw, layout.input_size);
        Ok(())
    }

    /// Writes a reply, which has the same form if the command failed.
    // Commands need the memory for the results, which only exist after them.
    #[inline(never)]
    fn reply<O: Outputs>(&mut self, layout: &Layout, result: Result<O>) {
        let mut results = Results::new();
        let result = result.map(|outputs| {
            outputs.reply(&mut results, |index| layout.output(index));
        });
        self.write_reply(layout, result, &mut results);
    }

    fn write_reply(&mut self, layout: &Layout, result: Result, results: &mut Results) {
        let counts = &layout.reply;
        let special = match counts.copy_handles + counts.move_handles {
            0 => SpecialHeader::NONE,
            _ => SpecialHeader::new(false, counts.copy_handles, counts.move_handles),
        };
        let raw_counts = MessageCounts {
            raw: 1 + layout.output_size.div_ceil(4),
            ..MessageCounts::default()
        };
        let buffer = self.message.buffer;
        let message = Message::build(buffer, self.tag, raw_counts, special);
        let copies = &mut results.copy_handles[..counts.copy_handles];
        for (index, handle) in copies.iter_mut().enumerate() {
            let raw = match core::mem::replace(handle, OutCopyHandle::NONE) {
                OutCopyHandle::Kept(handle) => handle,
                OutCopyHandle::Closed(handle) => self.closing[index].insert(handle).raw(),
            };
            buffer.set_handle(message.copy_handle(index), raw);
        }
        // The reply takes these handles, even if the client is gone.
        let moves = &mut results.move_handles[..counts.move_handles];
        for (index, handle) in moves.iter_mut().enumerate() {
            let raw = handle.take().map_or(Handle::INVALID, OwnedHandle::into_raw);
            buffer.set_handle(message.move_handle(index), raw);
        }
        let raw = message.layout.raw_data();
        buffer.set_u32(raw, Error::raw_result(result));
        message.write_raw(raw + 1, &results.raw, layout.output_size);
    }
}
