// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_results::{Error, Result, sf};
use ams_svc::Handle;
use ams_svc::ipc::{MapAliasDescriptor, MessageCounts, PointerDescriptor, SpecialHeader};
use ams_svc_user::{OwnedHandle, descriptor_address, descriptor_pointer};
use bytemuck::Pod;

use super::domain::DomainId;
use super::{
    ALIGNMENT, DomainInHeader, DomainOutHeader, HEADER_SIZE, IN_MAGIC, InHeader, OUT_MAGIC,
    OutHeader, control, domain_request,
};
use crate::argument::{Argument, Arguments, Outputs, RawData, Results};
use crate::buffer::RawBuffer;
use crate::forward::{ForwardSession, SHOULD_FORWARD};
use crate::handle::OutCopyHandle;
use crate::interface::{Cmif, Command};
use crate::layout::{BufferKind, Layout, MAX_BUFFERS, MAX_HANDLES, MAX_OBJECTS, Method};
use crate::message::{MESSAGE_SIZE, Message};
use crate::object::{AnyObject, Object};

/// What the requests of a session go to.
#[derive(Debug)]
pub(crate) enum Target {
    Object(AnyObject<Cmif>),
    Domain(DomainId),
}

/// The part of a server that owns the sessions and domains.
pub(crate) trait Host: Sync {
    /// Creates a session for the target and returns the end of the client.
    fn open_session(
        &self,
        target: Target,
        forward: Option<Object<ForwardSession>>,
    ) -> Result<OwnedHandle>;

    fn domain_object(&self, domain: DomainId, id: u32) -> Option<AnyObject<Cmif>>;

    /// Creates a domain with one session.
    fn create_domain(&self) -> Option<DomainId>;

    /// Adds a session to a domain.
    fn retain_domain(&self, domain: DomainId);

    /// Removes a session from a domain, which goes away with the last one.
    fn release_domain(&self, domain: DomainId);

    /// Gives every object an ID in the domain. IDs that are not zero are fixed.
    fn insert_objects(
        &self,
        domain: DomainId,
        objects: &mut [Option<AnyObject<Cmif>>],
        ids: &mut [u32],
    ) -> Result;

    fn remove_object(&self, domain: DomainId, id: u32) -> Option<AnyObject<Cmif>>;
}

/// What a session needs to receive a request.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reception<'a> {
    pub message: Message<'a>,
    /// Memory for pointer descriptors that only this session uses.
    pub pointer_buffer: RawBuffer,
    /// The session of the real service, if this server is between it and the client.
    pub forward: Option<&'a Object<ForwardSession>>,
}

impl Reception<'_> {
    /// Returns the offset of the first header, which is aligned.
    fn start(&self) -> usize {
        (self.message.layout.raw_data() * 4).next_multiple_of(ALIGNMENT)
    }

    /// Returns the value that the client passes on with a request of a type with context.
    ///
    /// It is the last word of the first header. Upstream takes the same word of the message instead,
    /// which is the padding or a part of the process ID.
    pub fn context(&self) -> u32 {
        let mut bytes = [0; 4];
        self.message.read_bytes(self.start() + 0xC, &mut bytes);
        u32::from_le_bytes(bytes)
    }
}

/// The objects in a request to a domain.
#[derive(Clone, Copy, Debug)]
struct DomainRequest {
    domain: DomainId,
    object_ids: [u32; MAX_OBJECTS],
    object_count: usize,
}

/// A request that a server is working on.
pub struct Call<'a> {
    reception: Reception<'a>,
    host: &'a dyn Host,
    version: TargetFirmware,
    domain: Option<DomainRequest>,
    /// The offset of the first header, which is aligned.
    start: usize,
    command_id: u32,
    interface_id: u32,
    is_mitm: bool,
    /// Whether the handles are still in the message.
    has_handles: bool,
    /// Handles that close when the client has its copy.
    closing: [Option<OwnedHandle>; MAX_HANDLES],
}

impl core::fmt::Debug for Call<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Call")
            .field("command_id", &self.command_id)
            .field("domain", &self.domain)
            .finish_non_exhaustive()
    }
}

fn take_index(count: &mut usize) -> usize {
    let index = *count;
    *count += 1;
    index
}

/// Handles that must stay open until the client has the reply.
#[derive(Debug)]
#[must_use]
pub(crate) struct Closing(#[allow(dead_code)] [Option<OwnedHandle>; MAX_HANDLES]);

impl<'a> Call<'a> {
    /// Runs a request and puts the reply into the message.
    ///
    /// An error means that there is no reply. With [`SHOULD_FORWARD`], the request still is complete
    /// and has to go to the real service. The message must come from the kernel, which filled in the
    /// addresses of the buffers.
    pub(crate) fn process(
        reception: Reception<'a>,
        host: &'a dyn Host,
        target: &mut Target,
        is_control: bool,
    ) -> Result<Closing> {
        let message = reception.message;
        // The raw data has padding, so that the headers can have their alignment.
        let size = (message.header.raw_count() * 4).checked_sub(ALIGNMENT);
        let start = reception.start();
        let mut call = Self {
            reception,
            host,
            version: ams_os::target_firmware(),
            domain: None,
            start,
            command_id: 0,
            interface_id: 0,
            is_mitm: false,
            has_handles: true,
            closing: [const { None }; MAX_HANDLES],
        };
        let result = match (target, size) {
            (_, None) => Err(sf::hipc::INVALID_REQUEST_SIZE),
            (target, Some(size)) if is_control => call.process_control(target, size),
            (Target::Object(object), Some(size)) => call.process_object(object, start, size),
            (Target::Domain(domain), Some(size)) => call.process_domain(*domain, size),
        };
        if result == Err(SHOULD_FORWARD) {
            let special = call.reception.message.special;
            let is_complete = call.has_handles || special.copy_handle_count() == 0;
            if is_complete && call.reception.forward.is_some() {
                return Err(SHOULD_FORWARD);
            }
            call.close_handles();
            return Err(sf::NOT_SUPPORTED);
        }
        call.close_handles();
        result.map(|()| Closing(call.closing))
    }

    /// Reads a value that is not larger than a header.
    fn read<T: Pod>(&self, offset: usize) -> T {
        let mut bytes = [0; HEADER_SIZE];
        let bytes = &mut bytes[..size_of::<T>()];
        self.reception.message.read_bytes(offset, bytes);
        bytemuck::pod_read_unaligned(bytes)
    }

    /// Closes the handles in the request, unless the command already has them.
    #[allow(unsafe_code)]
    fn close_handles(&mut self) {
        if core::mem::replace(&mut self.has_handles, false) {
            // SAFETY: The message still is the one from the kernel, and nothing took the handles.
            unsafe { self.reception.message.take_handles() }.for_each(drop);
        }
    }

    fn process_domain(&mut self, domain: DomainId, size: usize) -> Result {
        let rest = size
            .checked_sub(HEADER_SIZE)
            .ok_or(sf::cmif::INVALID_HEADER_SIZE)?;
        let header: DomainInHeader = self.read(self.start);
        match header.kind {
            // The real service has all objects that this server does not have.
            domain_request::SEND_MESSAGE | domain_request::CLOSE
                if self.reception.forward.is_some()
                    && self.host.domain_object(domain, header.object_id).is_none() =>
            {
                Err(SHOULD_FORWARD)
            }
            domain_request::SEND_MESSAGE => {
                let object = self
                    .host
                    .domain_object(domain, header.object_id)
                    .ok_or(sf::cmif::TARGET_NOT_FOUND)?;
                let data_size = usize::from(header.data_size);
                let object_count = usize::from(header.object_count);
                if data_size + object_count * size_of::<u32>() > rest {
                    return Err(sf::cmif::INVALID_HEADER_SIZE);
                }
                if object_count > MAX_OBJECTS {
                    return Err(sf::cmif::INVALID_NUM_IN_OBJECTS);
                }
                let data = self.start + HEADER_SIZE;
                let mut object_ids = [0; MAX_OBJECTS];
                for (index, id) in object_ids[..object_count].iter_mut().enumerate() {
                    *id = self.read(data + data_size + index * size_of::<u32>());
                }
                self.domain = Some(DomainRequest {
                    domain,
                    object_ids,
                    object_count,
                });
                self.process_object(&object, data, data_size)
            }
            domain_request::CLOSE => {
                // The object can send requests of its own when it goes away, so the handles must be
                // out of the message before. The client does not learn that an ID is not there.
                self.close_handles();
                drop(self.host.remove_object(domain, header.object_id));
                self.reception.message.buffer.clear();
                Ok(())
            }
            _ => Err(sf::cmif::INVALID_IN_HEADER),
        }
    }

    fn process_object(&mut self, object: &AnyObject<Cmif>, offset: usize, size: usize) -> Result {
        self.command_id = self.read_header(offset, size)?.command_id;
        self.interface_id = object.interface_id();
        self.is_mitm = object.is_mitm();
        object.dispatch(self)
    }

    /// Runs a command that is about the session itself.
    fn process_control(&mut self, target: &mut Target, size: usize) -> Result {
        self.command_id = self.read_header(self.start, size)?.command_id;
        self.interface_id = control::INTERFACE_ID;
        let host = self.host;
        let forward = self.reception.forward;
        match self.command_id {
            control::CONVERT_CURRENT_OBJECT_TO_DOMAIN => self.run(&control::VALUE_32, |_, _| {
                Ok(control::convert(host, target, forward))
            }),
            control::COPY_FROM_CURRENT_DOMAIN => {
                self.run(&control::MOVE_HANDLE_BY_ID, |arguments, _| {
                    let id = <u32 as Argument>::receive(arguments, 0)?;
                    Ok(control::copy(host, target, forward, id))
                })
            }
            control::CLONE_CURRENT_OBJECT => self.run(&control::MOVE_HANDLE, |_, _| {
                Ok(control::clone(host, target, forward))
            }),
            control::QUERY_POINTER_BUFFER_SIZE => {
                let size = self.reception.pointer_buffer.size as u16;
                self.run(&control::VALUE_16, |_, _| Ok(Ok(size)))
            }
            // The tag selects a part of the server in the original, but there is only one.
            control::CLONE_CURRENT_OBJECT_EX => self.run(&control::MOVE_HANDLE_BY_ID, |_, _| {
                Ok(control::clone(host, target, forward))
            }),
            _ => Err(sf::cmif::UNKNOWN_COMMAND_ID),
        }
    }

    fn read_header(&self, offset: usize, size: usize) -> Result<InHeader> {
        if size < HEADER_SIZE {
            return Err(sf::cmif::INVALID_HEADER_SIZE);
        }
        let header: InHeader = self.read(offset);
        let last_version = u32::from(self.version >= TargetFirmware::V5_0_0);
        if header.magic != IN_MAGIC || header.version > last_version {
            return Err(sf::cmif::INVALID_IN_HEADER);
        }
        Ok(header)
    }

    #[doc(hidden)]
    pub fn find<'t, I: ?Sized>(
        &self,
        commands: &'t [Command<I, Cmif>],
    ) -> Option<&'t Command<I, Cmif>> {
        Command::find(commands, self.command_id, self.version)
    }

    #[doc(hidden)]
    pub const fn unknown_command(&self) -> Error {
        match self.is_mitm {
            true => SHOULD_FORWARD,
            false => sf::cmif::UNKNOWN_COMMAND_ID,
        }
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
            Ok(outputs) => self.reply(layout, &arguments, outputs),
            Err(error) if sf::internal::REQUEST_CONTEXT_CHANGED.contains(error) => Err(error),
            Err(SHOULD_FORWARD) if self.is_mitm => Err(SHOULD_FORWARD),
            Err(error) => {
                self.reply_error(error);
                Ok(())
            }
        }
    }

    /// The size of the headers in the raw data.
    const fn headers_size(&self) -> usize {
        match self.domain {
            Some(_) => 2 * HEADER_SIZE,
            None => HEADER_SIZE,
        }
    }

    /// Fills in the arguments if the request has exactly what the command takes.
    fn receive(&mut self, layout: &Layout, arguments: &mut Arguments) -> Result {
        let Reception { message, .. } = self.reception;
        let counts = &layout.request;
        if let Some(domain) = &self.domain
            && domain.object_count != counts.objects
        {
            return Err(sf::cmif::INVALID_NUM_IN_OBJECTS);
        }

        let mut data_size = layout.input_size + self.headers_size();
        if self.domain.is_some() {
            data_size += counts.objects * size_of::<u32>();
        }
        // The sizes of the output pointer buffers follow the data, but without its alignment.
        let sizes = ALIGNMENT + data_size;
        let raw_size = (sizes + counts.sized_out_pointers * size_of::<u16>()).next_multiple_of(4);
        // The number of receive list entries does not matter.
        let is_valid = message.special.has_process_id() == layout.takes_process_id
            && message.header.pointer_count() == counts.in_pointers
            && message.header.send_count() == counts.in_map_aliases
            && message.header.receive_count() == counts.out_map_aliases
            && message.header.exchange_count() == 0
            && message.special.copy_handle_count() == counts.copy_handles
            && message.special.move_handle_count() == 0
            && message.header.raw_count() * 4 >= raw_size;
        if !is_valid {
            return Err(sf::hipc::INVALID_CMIF_REQUEST);
        }

        self.receive_buffers(
            layout.buffers(),
            message.layout.raw_data() * 4 + sizes,
            &mut arguments.buffers,
        )?;

        if counts.objects > 0 {
            let domain = self.domain.as_ref().ok_or(sf::NOT_SUPPORTED)?;
            for (object, &id) in arguments.objects.iter_mut().zip(&domain.object_ids) {
                *object = self.host.domain_object(domain.domain, id);
            }
        }

        arguments.process_id = message.process_id().unwrap_or(0);
        self.has_handles = false;
        // SAFETY: The message still is the one from the kernel, and nothing took the handles.
        #[allow(unsafe_code)]
        let handles = unsafe { message.take_handles() };
        for (slot, handle) in arguments.copy_handles.iter().zip(handles) {
            slot.set(handle);
        }
        let values = self.start + self.headers_size();
        message.read_raw(values / 4, &mut arguments.raw, layout.input_size);
        Ok(())
    }

    /// Finds the memory for every buffer.
    ///
    /// The kernel puts input pointer buffers at the start of the pointer buffer. The output ones
    /// go to its end, and must not reach the others.
    fn receive_buffers(
        &self,
        kinds: &[BufferKind],
        mut sizes: usize,
        buffers: &mut [RawBuffer; MAX_BUFFERS],
    ) -> Result {
        let Reception {
            message,
            pointer_buffer,
            ..
        } = self.reception;
        let mut pointers = 0;
        let mut sends = 0;
        let mut receives = 0;
        let mut are_attributes_valid = true;
        let mut has_out_pointer = false;
        // Offsets in the pointer buffer. Without a value, the output buffers are too large.
        let mut head = Some(pointer_buffer.size);
        let mut tail = 0;

        for (buffer, kind) in buffers.iter_mut().zip(kinds) {
            let mut mapped = None;
            if kind.uses_map_alias() {
                let index = match kind.is_output {
                    true => message.receive(take_index(&mut receives)),
                    false => message.send(take_index(&mut sends)),
                };
                let descriptor: MapAliasDescriptor = message.buffer.get(index);
                if kind.method == Method::MapAlias || descriptor.address() != 0 {
                    are_attributes_valid &= descriptor.attribute() == kind.attribute;
                    mapped = Some(RawBuffer {
                        pointer: descriptor_pointer(descriptor.address()),
                        size: descriptor.size() as usize,
                        is_mapped: true,
                        is_output: kind.is_output,
                    });
                }
            }

            let mut pointer = None;
            if kind.uses_pointer() && !kind.is_output {
                let index = message.pointer(take_index(&mut pointers));
                let descriptor: PointerDescriptor = message.buffer.get(index);
                if mapped.is_none() {
                    let start = descriptor_pointer(descriptor.address());
                    let size = descriptor.size();
                    if size > 0 {
                        // The kernel only writes there. The slices for these buffers rely on it.
                        let end = start
                            .addr()
                            .checked_sub(pointer_buffer.pointer.addr())
                            .and_then(|offset| offset.checked_add(size))
                            .filter(|&end| end <= pointer_buffer.size)
                            .ok_or(sf::hipc::INVALID_CMIF_REQUEST)?;
                        tail = tail.max(end);
                    }
                    pointer = Some(RawBuffer {
                        pointer: start,
                        size,
                        is_mapped: false,
                        is_output: kind.is_output,
                    });
                }
            }
            if kind.uses_pointer() && kind.is_output {
                has_out_pointer = true;
                let size = match kind.fixed_size {
                    0 => {
                        // Every such buffer has a size, even if the client maps the memory.
                        let size: u16 = self.read(sizes);
                        sizes += size_of::<u16>();
                        usize::from(size)
                    }
                    size => size,
                };
                if mapped.is_none() {
                    head = head
                        .and_then(|head| head.checked_sub(size))
                        .map(|head| head / ALIGNMENT * ALIGNMENT);
                    pointer = head.map(|head| RawBuffer {
                        pointer: pointer_buffer.pointer.wrapping_add(head),
                        size,
                        is_mapped: false,
                        is_output: kind.is_output,
                    });
                }
            }
            *buffer = mapped.or(pointer).unwrap_or(RawBuffer::EMPTY);
        }

        if !are_attributes_valid {
            return Err(sf::hipc::INVALID_CMIF_REQUEST);
        }
        if has_out_pointer && head.is_none_or(|head| tail > head) {
            return Err(sf::hipc::POINTER_BUFFER_TOO_SMALL);
        }
        Ok(())
    }

    fn out_header(&self, result: Result) -> OutHeader {
        OutHeader {
            magic: OUT_MAGIC,
            version: 0,
            result: Error::raw_result(result),
            token: self.interface_id,
        }
    }

    /// Writes the headers of the reply and returns it with the word where they start.
    fn build(
        &self,
        raw_size: usize,
        pointers: usize,
        copy_handles: usize,
        move_handles: usize,
    ) -> (Message<'a>, usize) {
        let counts = MessageCounts {
            pointers,
            raw: raw_size.div_ceil(4) + ALIGNMENT / 4,
            ..MessageCounts::default()
        };
        let special = match copy_handles + move_handles {
            0 => SpecialHeader::NONE,
            _ => SpecialHeader::new(false, copy_handles, move_handles),
        };
        let message = Message::build(self.reception.message.buffer, 0, counts, special);
        let raw = message.layout.raw_data();
        // Nothing of the request stays in the padding.
        for word in raw..raw + counts.raw {
            message.buffer.set_u32(word, 0);
        }
        (message, raw.next_multiple_of(ALIGNMENT / 4))
    }

    fn reply_error(&self, error: Error) {
        let mut raw = RawData::ZERO;
        let size = self.headers_size();
        // The header of the domain says that there are no objects, so it is zero.
        raw.0[size - HEADER_SIZE..size]
            .copy_from_slice(bytemuck::bytes_of(&self.out_header(Err(error))));
        let (message, start) = self.build(size, 0, 0, 0);
        message.write_raw(start, &raw, size);
    }

    // Commands need the memory for the results, which only exist after them.
    #[inline(never)]
    fn reply<O: Outputs>(&mut self, layout: &Layout, arguments: &Arguments, outputs: O) -> Result {
        let mut results = Results::new();
        outputs.reply(&mut results, |index| layout.output(index));
        self.write_reply(layout, arguments, &mut results)
    }

    fn write_reply(
        &mut self,
        layout: &Layout,
        arguments: &Arguments,
        results: &mut Results,
    ) -> Result {
        let counts = &layout.reply;
        let headers = self.headers_size();
        let mut raw = RawData::ZERO;
        let mut raw_size = headers + layout.output_size;
        raw.0[headers..raw_size].copy_from_slice(&results.raw.0[..layout.output_size]);
        raw.0[headers - HEADER_SIZE..headers]
            .copy_from_slice(bytemuck::bytes_of(&self.out_header(Ok(()))));

        let objects = &mut results.objects[..counts.objects];
        let mut sessions = [const { None }; MAX_OBJECTS];
        let mut session_count = 0;
        match &self.domain {
            Some(domain) => {
                let ids = &mut results.object_ids[..counts.objects];
                self.host.insert_objects(domain.domain, objects, ids)?;
                let header = DomainOutHeader {
                    object_count: counts.objects as u32,
                    reserved: [0; 3],
                };
                raw.0[..HEADER_SIZE].copy_from_slice(bytemuck::bytes_of(&header));
                let ids: &[u8] = bytemuck::cast_slice(ids);
                raw.0[raw_size..][..ids.len()].copy_from_slice(ids);
                raw_size += ids.len();
            }
            None => {
                session_count = counts.objects;
                for (session, object) in sessions.iter_mut().zip(objects) {
                    if let Some(object) = object.take() {
                        *session = Some(self.host.open_session(Target::Object(object), None)?);
                    }
                }
            }
        }

        let (message, start) = self.build(
            raw_size,
            layout.request.out_pointers,
            counts.copy_handles,
            counts.move_handles + session_count,
        );
        message.write_raw(start, &raw, raw_size);

        let out_pointers = layout
            .buffers()
            .iter()
            .zip(&arguments.buffers)
            .filter(|(kind, _)| kind.is_output && kind.uses_pointer());
        for (index, (_, buffer)) in out_pointers.enumerate() {
            let descriptor = match buffer.is_mapped {
                true => PointerDescriptor::new(0, 0, index),
                false => {
                    let bytes = core::ptr::slice_from_raw_parts(buffer.pointer, buffer.size);
                    PointerDescriptor::new(descriptor_address(bytes), buffer.size, index)
                }
            };
            message.buffer.set(message.pointer(index), descriptor);
        }

        let copies = &mut results.copy_handles[..counts.copy_handles];
        for (index, handle) in copies.iter_mut().enumerate() {
            let raw = match core::mem::replace(handle, OutCopyHandle::NONE) {
                OutCopyHandle::Kept(handle) => handle,
                OutCopyHandle::Closed(handle) => self.closing[index].insert(handle).raw(),
            };
            message.buffer.set_handle(message.copy_handle(index), raw);
        }
        // The reply takes these handles, even if the client is gone.
        let sessions = &mut sessions[..session_count];
        let moves = &mut results.move_handles[..counts.move_handles];
        for (index, handle) in sessions.iter_mut().chain(moves).enumerate() {
            let raw = handle.take().map_or(Handle::INVALID, OwnedHandle::into_raw);
            message.buffer.set_handle(message.move_handle(index), raw);
        }
        debug_assert!(message.layout.words() * 4 <= MESSAGE_SIZE);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::AtomicU32;

    use ams_svc::ipc::{MessageBuffer, MessageCounts, SpecialHeader};
    use ams_svc_user::{descriptor_address, simulation};

    use super::*;
    use crate::cmif::command_type;
    use crate::{InPointerBuffer, ServerManager, interface};

    interface! {
        trait ISize(1) => SizeClient {
            [0] fn sum(&self, input: InPointerBuffer<'_>) -> Result<u32>;
        }
    }

    struct Size;

    impl ISize for Size {
        fn sum(&self, input: InPointerBuffer<'_>) -> Result<u32> {
            Ok(input.as_slice().iter().map(|&byte| u32::from(byte)).sum())
        }
    }

    /// The kernel never writes such a descriptor, so no client can test this.
    #[test]
    fn refuses_pointers_outside_of_the_memory_of_the_session() {
        static HOST: ServerManager<0, 1> = ServerManager::new();
        const SIZE: usize = 0x40;

        simulation::run(|| {
            let mut memory = [1_u8; SIZE * 3];
            let pointer = memory.as_mut_ptr().wrapping_add(SIZE);
            let pointer_buffer = RawBuffer {
                pointer,
                size: SIZE,
                is_mapped: false,
                is_output: true,
            };
            let start = descriptor_address(core::ptr::slice_from_raw_parts(pointer, SIZE));
            let process = |address: u64, size: usize| {
                let words = [const { AtomicU32::new(0) }; MESSAGE_SIZE / 4];
                let buffer = MessageBuffer::new(&words);
                let counts = MessageCounts {
                    pointers: 1,
                    raw: 8,
                    ..MessageCounts::default()
                };
                let message =
                    Message::build(buffer, command_type::REQUEST, counts, SpecialHeader::NONE);
                buffer.set(message.pointer(0), PointerDescriptor::new(address, size, 0));
                buffer.set_u32(message.layout.raw_data(), IN_MAGIC);
                let reception = Reception {
                    message,
                    pointer_buffer,
                    forward: None,
                };
                let object = Object::<dyn ISize>::from_static(&Size);
                let mut target = Target::Object(object.into());
                Call::process(reception, &HOST, &mut target, false).map(drop)?;
                // The value follows the header, which starts at the next aligned place.
                Ok(buffer.get_u32(8))
            };

            let refused = Err(sf::hipc::INVALID_CMIF_REQUEST);
            let size = SIZE as u64;
            assert_eq!(process(start, SIZE), Ok(0x40));
            assert_eq!(process(start + 1, SIZE - 1), Ok(0x3F));
            assert_eq!(process(start + size, 0), Ok(0));
            assert_eq!(process(0, 0), Ok(0));
            assert_eq!(process(0, 1), refused);
            assert_eq!(process(start - 1, 1), refused);
            assert_eq!(process(start - 1, SIZE), refused);
            assert_eq!(process(start + 1, SIZE), refused);
            assert_eq!(process(start + size, 1), refused);
            assert_eq!(process(start, SIZE + 1), refused);
            assert_eq!(process(0x7F_FFFF_FFFF, 0xFFFF), refused);
        });
    }
}
