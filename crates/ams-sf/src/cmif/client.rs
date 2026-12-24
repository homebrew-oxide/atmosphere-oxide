// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_results::{Error, Result, sf};
use ams_svc::Handle;
use ams_svc::ipc::{
    MapAliasDescriptor, MessageBuffer, MessageCounts, PointerDescriptor, ReceiveListCountType,
    ReceiveListEntry, SpecialHeader,
};
use ams_svc_user::{OwnedHandle, descriptor_address};

use super::{
    ALIGNMENT, DomainInHeader, DomainOutHeader, HEADER_SIZE, IN_MAGIC, InHeader, OUT_MAGIC,
    OutHeader, command_type, control, domain_request,
};
use crate::argument::{ObjectId, Parameters, RawData, Response, ResponseValues};
use crate::buffer::RawBuffer;
use crate::client::{Connection, NewObject, transact};
use crate::layout::{Layout, MAX_HANDLES, MAX_OBJECTS, Method};
use crate::message::Message;

/// Where a request goes.
#[derive(Clone, Copy)]
struct Route {
    session: Handle,
    object_id: Option<ObjectId>,
    pointer_buffer_size: u16,
    process_id: u64,
    is_control: bool,
}

/// Sends a command and puts the parts of the reply into a new response.
#[doc(hidden)]
pub fn send<C: Connection>(
    connection: &C,
    command_id: u32,
    layout: &Layout,
    request: &Parameters<'_>,
    response: &mut Response<C::Object>,
) -> Result {
    let route = Route {
        session: connection.session(),
        object_id: connection.object_id(),
        pointer_buffer_size: connection.pointer_buffer_size(),
        process_id: connection.process_id(),
        is_control: false,
    };
    let objects = send_to(route, command_id, layout, request, &mut response.values)?;
    for (target, object) in response.objects.iter_mut().zip(objects) {
        *target = object.and_then(|object| connection.object(object));
    }
    Ok(())
}

type NewObjects = [Option<NewObject>; MAX_OBJECTS];

fn send_to(
    route: Route,
    command_id: u32,
    layout: &Layout,
    request: &Parameters<'_>,
    response: &mut ResponseValues,
) -> Result<NewObjects> {
    let buffers = layout.buffers().iter().zip(&request.buffers);
    for (kind, buffer) in buffers {
        // A layout for other parameters could let the server write to memory that is only borrowed.
        assert!(buffer.is_output || !kind.is_output || buffer.size == 0);
        // The size in a pointer descriptor has 16 bits.
        if kind.method == Method::Pointer && buffer.size > usize::from(u16::MAX) {
            return Err(sf::hipc::POINTER_BUFFER_TOO_SMALL);
        }
    }
    // SAFETY: The parameters borrow the buffers until the reply is there, mutably if the server
    // writes them.
    #[allow(unsafe_code)]
    unsafe {
        transact(
            route.session,
            |message| write_request(message, route, command_id, layout, request),
            |message| read_reply(message, route, layout, response),
        )
    }
}

fn address(buffer: RawBuffer) -> u64 {
    match buffer.size {
        0 => 0,
        size => descriptor_address(core::ptr::slice_from_raw_parts(buffer.pointer, size)),
    }
}

/// Writes the headers for a command and returns their size.
fn write_headers(
    raw: &mut RawData,
    route: Route,
    command_id: u32,
    layout: &Layout,
    context: u32,
) -> usize {
    let mut size = 0;
    if let Some(id) = route.object_id {
        let header = DomainInHeader {
            kind: domain_request::SEND_MESSAGE,
            object_count: layout.request.objects as u8,
            data_size: (HEADER_SIZE + layout.exact_input_size) as u16,
            object_id: id.0,
            reserved: 0,
            token: context,
        };
        raw.0[..HEADER_SIZE].copy_from_slice(bytemuck::bytes_of(&header));
        size += HEADER_SIZE;
    }
    let header = InHeader {
        magic: IN_MAGIC,
        version: u32::from(context != 0),
        command_id,
        token: match route.object_id {
            Some(_) => 0,
            None => context,
        },
    };
    raw.0[size..size + HEADER_SIZE].copy_from_slice(bytemuck::bytes_of(&header));
    size + HEADER_SIZE
}

fn write_request(
    buffer: MessageBuffer<'_>,
    route: Route,
    command_id: u32,
    layout: &Layout,
    request: &Parameters<'_>,
) {
    // Older services refuse requests with a context.
    let context = match ams_os::target_firmware() >= TargetFirmware::V5_0_0 {
        true => ams_os::thread::current().ipc_inline_context(),
        false => 0,
    };
    let counts = &layout.request;
    let mut raw = RawData::ZERO;
    let headers = write_headers(&mut raw, route, command_id, layout, context);
    let mut data_size = headers + layout.exact_input_size;
    raw.0[headers..data_size].copy_from_slice(&request.raw.0[..layout.exact_input_size]);
    if route.object_id.is_some() {
        let ids: &[u8] = bytemuck::cast_slice(&request.objects[..counts.objects]);
        raw.0[data_size..][..ids.len()].copy_from_slice(ids);
        data_size += ids.len();
    }
    data_size = data_size.next_multiple_of(size_of::<u16>());
    let raw_size = ALIGNMENT + data_size + counts.sized_out_pointers * size_of::<u16>();

    let tag = match (route.is_control, context) {
        (false, 0) => command_type::REQUEST,
        (false, _) => command_type::REQUEST_WITH_CONTEXT,
        (true, 0) => command_type::CONTROL,
        (true, _) => command_type::CONTROL_WITH_CONTEXT,
    };
    let receive_list = match counts.out_pointers as u32 {
        0 => ReceiveListCountType::NONE,
        entries => ReceiveListCountType(entries + ReceiveListCountType::COUNT_OFFSET),
    };
    let message = Message::build(
        buffer,
        tag,
        MessageCounts {
            pointers: counts.in_pointers,
            sends: counts.in_map_aliases,
            receives: counts.out_map_aliases,
            exchanges: 0,
            raw: raw_size.div_ceil(4),
            receive_list,
        },
        layout.request_special(),
    );
    if layout.takes_process_id {
        buffer.set_u64(message.layout.special_data(), route.process_id);
    }
    for (index, &handle) in request.copy_handles[..counts.copy_handles]
        .iter()
        .enumerate()
    {
        buffer.set_handle(message.copy_handle(index), handle);
    }

    let raw_data = message.layout.raw_data();
    for word in raw_data..raw_data + message.header.raw_count() {
        buffer.set_u32(word, 0);
    }
    message.write_raw(raw_data.next_multiple_of(ALIGNMENT / 4), &raw, data_size);
    // The sizes of the output pointer buffers do not have the alignment of the data before them.
    let mut sizes = raw_data * 4 + ALIGNMENT + data_size;

    let mut pointer_space = usize::from(route.pointer_buffer_size);
    let (mut pointers, mut sends) = (0, 0);
    let (mut receives, mut entries) = (0, 0);
    for (kind, &memory) in layout.buffers().iter().zip(&request.buffers) {
        let is_pointer = match kind.method {
            Method::Pointer => true,
            Method::MapAlias => false,
            Method::AutoSelect => pointer_space != 0 && memory.size <= pointer_space,
        };
        let (pointer, mapped) = match is_pointer {
            true => (memory, RawBuffer::EMPTY),
            false => (RawBuffer::EMPTY, memory),
        };
        if kind.uses_pointer() {
            pointer_space = pointer_space.saturating_sub(pointer.size);
            if kind.is_output {
                let entry = ReceiveListEntry::new(address(pointer), pointer.size);
                buffer.set(message.layout.receive_list() + entries * 2, entry);
                entries += 1;
                if kind.fixed_size == 0 {
                    message.write_u16(sizes, pointer.size as u16);
                    sizes += size_of::<u16>();
                }
            } else {
                let descriptor = PointerDescriptor::new(address(pointer), pointer.size, pointers);
                buffer.set(message.pointer(pointers), descriptor);
                pointers += 1;
            }
        }
        if kind.uses_map_alias() {
            let descriptor =
                MapAliasDescriptor::new(address(mapped), mapped.size as u64, kind.attribute);
            let (index, count) = match kind.is_output {
                true => (message.receive(receives), &mut receives),
                false => (message.send(sends), &mut sends),
            };
            buffer.set(index, descriptor);
            *count += 1;
        }
    }
}

fn read_reply(
    buffer: MessageBuffer<'_>,
    route: Route,
    layout: &Layout,
    response: &mut ResponseValues,
) -> Result<NewObjects> {
    // SAFETY: The message is a reply from the kernel, and nothing else has its handles.
    #[allow(unsafe_code)]
    let message = unsafe { Message::from_kernel(buffer) }?;
    let copy_count = message.special.copy_handle_count();
    let mut sessions = [const { None }; MAX_HANDLES];
    let session_count = match route.object_id {
        Some(_) => 0,
        None => layout.reply.objects,
    };
    // SAFETY: As above.
    #[allow(unsafe_code)]
    let handles = unsafe { message.take_handles() };
    for (index, handle) in handles.enumerate() {
        let slot = match index.checked_sub(copy_count) {
            None => response.copy_handles.get_mut(index),
            Some(index) if index < session_count => sessions.get_mut(index),
            Some(index) => response.move_handles.get_mut(index - session_count),
        };
        // A handle that the command does not have closes here.
        if let Some(slot) = slot {
            *slot = handle;
        }
    }

    let start = message.layout.raw_data().next_multiple_of(ALIGNMENT / 4);
    let mut headers = HEADER_SIZE;
    let objects = layout.reply.objects;
    let mut size = HEADER_SIZE + layout.output_size;
    if route.object_id.is_some() {
        headers += HEADER_SIZE;
        size += HEADER_SIZE + objects * size_of::<u32>();
    }
    let raw_size = message.header.raw_count() * 4;
    if raw_size < ALIGNMENT + headers {
        return Err(sf::hipc::INVALID_CMIF_REQUEST);
    }
    let mut raw = RawData::ZERO;
    message.read_raw(start, &mut raw, size);
    let header: OutHeader = bytemuck::pod_read_unaligned(&raw.0[headers - HEADER_SIZE..headers]);
    if header.magic != OUT_MAGIC {
        return Err(sf::hipc::INVALID_CMIF_REQUEST);
    }
    Error::check(header.result)?;
    if raw_size < ALIGNMENT + size {
        return Err(sf::hipc::INVALID_CMIF_REQUEST);
    }

    let values = headers..headers + layout.output_size;
    response.raw.0[..layout.output_size].copy_from_slice(&raw.0[values.clone()]);
    let mut new_objects = [const { None }; MAX_OBJECTS];
    if route.object_id.is_some() {
        let header: DomainOutHeader = bytemuck::pod_read_unaligned(&raw.0[..HEADER_SIZE]);
        if header.object_count as usize != objects {
            return Err(sf::hipc::INVALID_CMIF_REQUEST);
        }
        let (ids, _) = raw.0[values.end..size].as_chunks::<4>();
        for (object, &id) in new_objects.iter_mut().zip(ids) {
            let id = u32::from_le_bytes(id);
            *object = (id != 0).then_some(NewObject::Domain(ObjectId(id)));
        }
    } else {
        for (object, session) in new_objects.iter_mut().zip(sessions) {
            *object = session.map(NewObject::Session);
        }
    }
    Ok(new_objects)
}

/// Sends a request about the session itself, which never returns an object.
fn send_control(
    connection: &impl Connection,
    command_id: u32,
    layout: &Layout,
    request: &Parameters<'_>,
) -> Result<ResponseValues> {
    let route = Route {
        session: connection.session(),
        object_id: None,
        pointer_buffer_size: 0,
        process_id: 0,
        is_control: true,
    };
    let mut response = ResponseValues::new();
    send_to(route, command_id, layout, request, &mut response)?;
    Ok(response)
}

pub(crate) fn query_pointer_buffer_size(connection: &impl Connection) -> Result<u16> {
    let response = send_control(
        connection,
        control::QUERY_POINTER_BUFFER_SIZE,
        &control::VALUE_16,
        &Parameters::new(),
    )?;
    let [low, high, ..] = response.raw.0;
    Ok(u16::from_le_bytes([low, high]))
}

pub(crate) fn clone_object(connection: &impl Connection) -> Result<OwnedHandle> {
    let mut response = send_control(
        connection,
        control::CLONE_CURRENT_OBJECT,
        &control::MOVE_HANDLE,
        &Parameters::new(),
    )?;
    response.move_handles[0]
        .take()
        .ok_or(sf::hipc::INVALID_CMIF_REQUEST)
}

pub(crate) fn copy_from_current_domain(
    connection: &impl Connection,
    id: ObjectId,
) -> Result<OwnedHandle> {
    let mut request = Parameters::new();
    request.raw.0[..4].copy_from_slice(&id.0.to_le_bytes());
    let mut response = send_control(
        connection,
        control::COPY_FROM_CURRENT_DOMAIN,
        &control::MOVE_HANDLE_BY_ID,
        &request,
    )?;
    response.move_handles[0]
        .take()
        .ok_or(sf::hipc::INVALID_CMIF_REQUEST)
}

pub(crate) fn convert_to_domain(connection: &impl Connection) -> Result<ObjectId> {
    let response = send_control(
        connection,
        control::CONVERT_CURRENT_OBJECT_TO_DOMAIN,
        &control::VALUE_32,
        &Parameters::new(),
    )?;
    let (values, _) = response.raw.0.as_chunks::<4>();
    Ok(ObjectId(u32::from_le_bytes(values[0])))
}

/// Tells the server that the session closes.
pub(crate) fn close(session: Handle) -> Result {
    let write = |message: MessageBuffer<'_>| {
        let counts = MessageCounts::default();
        Message::build(message, command_type::CLOSE, counts, SpecialHeader::NONE);
    };
    // SAFETY: The request has no descriptors and no handles.
    #[allow(unsafe_code)]
    unsafe {
        transact(session, write, |_| Ok(()))
    }
}

/// Tells the server to drop an object of a domain.
pub(crate) fn close_object(session: Handle, id: ObjectId) -> Result {
    let write = |buffer: MessageBuffer<'_>| {
        let counts = MessageCounts {
            raw: (ALIGNMENT + HEADER_SIZE) / 4,
            ..MessageCounts::default()
        };
        let message = Message::build(buffer, command_type::REQUEST, counts, SpecialHeader::NONE);
        let header = DomainInHeader {
            kind: domain_request::CLOSE,
            object_count: 0,
            data_size: 0,
            object_id: id.0,
            reserved: 0,
            token: 0,
        };
        let mut raw = RawData::ZERO;
        raw.0[..HEADER_SIZE].copy_from_slice(bytemuck::bytes_of(&header));
        let start = message.layout.raw_data();
        for word in start..start + counts.raw {
            buffer.set_u32(word, 0);
        }
        message.write_raw(start.next_multiple_of(ALIGNMENT / 4), &raw, HEADER_SIZE);
    };
    // SAFETY: The request has no descriptors and no handles.
    #[allow(unsafe_code)]
    unsafe {
        transact(session, write, |_| Ok(()))
    }
}
