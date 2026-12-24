// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sessions, the ports that make them, and the requests that go through them.

use ams_kern::current;
use ams_kern::event::Event;
use ams_kern::light_session::{LightClientSession, LightServerSession, LightSession, Message};
use ams_kern::names::{self, Name};
use ams_kern::object::KernelObject;
use ams_kern::port::{ClientPort, Port, ServerPort};
use ams_kern::process::Process;
use ams_kern::session::{ClientSession, ServerSession, Session, UserBuffer};
use ams_kern::sync::WaitObjects;
use ams_kern_arch::user;
use ams_kern_base::slab::{self, KRef};
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::scheduler::Timeout;
use ams_results::{Error, Result, svc};
use ams_svc::abi::Registers;
use ams_svc::{Address, Handle, Size, UserPointer};

use super::memory::{check_array, ensure, pages};
use super::object;
use super::sync::{handle_count, index_or_none, open_objects};
use crate::time;

/// Adds two objects to the handles of a process, or none of them.
fn add_pair(
    process: &Process,
    first: KernelObject,
    second: KernelObject,
) -> Result<(Handle, Handle)> {
    let first = process.add_handle(first)?;
    let second = process.add_handle(second).inspect_err(|_| {
        // Another thread can have closed it already.
        let _ = process.remove_handle(first);
    })?;
    Ok((first, second))
}

/// Reserves a handle, and gives it to the object that `create` returns.
fn add_new(process: &Process, create: impl FnOnce() -> Result<KernelObject>) -> Result<Handle> {
    let reservation = process.reserve_handle()?;
    match create() {
        Ok(object) => {
            let handle = reservation.handle();
            process.register_handle(reservation, object);
            Ok(handle)
        }
        Err(error) => {
            process.unreserve_handle(reservation);
            Err(error)
        }
    }
}

/// Creates a session and a handle for each end. The kernel has no use for the name.
#[doc(alias = "CreateSession")]
pub fn create_session(
    out_server: &mut Handle,
    out_client: &mut Handle,
    is_light: bool,
    _name: Address,
) -> Result {
    let process = current::process();
    let limit = process.resource_limit();
    let (server, client) = if is_light {
        let (server, client) = LightSession::create(limit)?;
        (
            KernelObject::LightServerSession(server),
            KernelObject::LightClientSession(client),
        )
    } else {
        let (server, client) = Session::create(limit)?;
        (
            KernelObject::ServerSession(server),
            KernelObject::ClientSession(client),
        )
    };
    (*out_server, *out_client) = add_pair(&process, server, client)?;
    Ok(())
}

/// Returns a handle for the server of the next session of a port.
#[doc(alias = "AcceptSession")]
pub fn accept_session(out_handle: &mut Handle, port: Handle) -> Result {
    let process = current::process();
    let port: KRef<ServerPort> = process.get(port)?;
    *out_handle = add_new(&process, || port.accept().ok_or(svc::NOT_FOUND))?;
    Ok(())
}

/// Creates a port and a handle for each end.
#[doc(alias = "CreatePort")]
pub fn create_port(
    out_server: &mut Handle,
    out_client: &mut Handle,
    max_sessions: i32,
    is_light: bool,
    name: Address,
) -> Result {
    ensure(max_sessions > 0, svc::OUT_OF_RANGE)?;
    let (server, client) = Port::create(max_sessions, is_light, name.0 as u64)?;
    (*out_client, *out_server) = add_pair(
        &current::process(),
        KernelObject::ClientPort(client),
        KernelObject::ServerPort(server),
    )?;
    Ok(())
}

/// Reads the name of a port. If it is too long, the last byte is not zero.
fn read_name(address: UserPointer<u8>) -> Result<Name> {
    let mut name = [0; size_of::<Name>()];
    let start = ProcessAddress::new(address.address() as u64);
    user::read_string(start, &mut name).map_err(|_| svc::INVALID_POINTER)?;
    let length = name.iter().position(|&byte| byte == 0);
    check_array(address.address(), length.unwrap_or(name.len()) + 1, 1)?;
    Ok(name)
}

fn check_name(name: &Name) -> Result {
    ensure(name[name.len() - 1] == 0, svc::OUT_OF_RANGE)
}

/// Creates a port that all processes can find by its name. Without sessions, this
/// removes the name.
#[doc(alias = "ManageNamedPort")]
pub fn manage_named_port(
    out_server: &mut Handle,
    name: UserPointer<u8>,
    max_sessions: i32,
) -> Result {
    let name = read_name(name)?;
    ensure(max_sessions >= 0, svc::OUT_OF_RANGE)?;
    check_name(&name)?;
    if max_sessions == 0 {
        return names::remove(&name);
    }
    let process = current::process();
    let (server, client) = Port::create(max_sessions, false, 0)?;
    let handle = process.add_handle(KernelObject::ServerPort(server))?;
    names::add(&name, &client).inspect_err(|_| {
        let _ = process.remove_handle(handle);
    })?;
    *out_server = handle;
    Ok(())
}

/// Creates a session with the port that has a name.
#[doc(alias = "ConnectToNamedPort")]
pub fn connect_to_named_port(out_handle: &mut Handle, name: UserPointer<u8>) -> Result {
    let name = read_name(name)?;
    check_name(&name)?;
    let port = names::find(&name).ok_or(svc::NOT_FOUND)?;
    connect(out_handle, &port)
}

/// Creates a session with a port.
#[doc(alias = "ConnectToPort")]
pub fn connect_to_port(out_handle: &mut Handle, port: Handle) -> Result {
    let port: KRef<ClientPort> = object(port)?;
    connect(out_handle, &port)
}

fn connect(out_handle: &mut Handle, port: &ClientPort) -> Result {
    let process = current::process();
    *out_handle = add_new(&process, || port.connect(process.resource_limit()))?;
    Ok(())
}

/// Sends the message in the thread local region and waits for the reply.
#[doc(alias = "SendSyncRequest")]
pub fn send_sync_request(session: Handle) -> Result {
    let session: KRef<ClientSession> = object(session)?;
    session.send(None)
}

/// Locks memory of the current process for a message.
fn lock_buffer(process: &Process, address: Address, size: Size) -> Result<UserBuffer> {
    let (address, size) = pages(address.0 as u64, size.0 as u64, svc::INVALID_CURRENT_MEMORY)?;
    UserBuffer::lock(process, address, size)
}

/// Uses memory of the current process for messages while `run` runs.
fn with_buffer(address: Address, size: Size, run: impl FnOnce(&UserBuffer) -> Result) -> Result {
    let process = current::process();
    let buffer = lock_buffer(&process, address, size)?;
    let result = run(&buffer);
    let unlocked = buffer.unlock(&process);
    result.and(unlocked)
}

/// Sends the message in a buffer and waits for the reply.
#[doc(alias = "SendSyncRequestWithUserBuffer")]
pub fn send_sync_request_with_user_buffer(address: Address, size: Size, session: Handle) -> Result {
    with_buffer(address, size, |buffer| {
        let session: KRef<ClientSession> = object(session)?;
        session.send(Some(buffer))
    })
}

/// Sends the message in a buffer. The process gets an event for the reply.
#[doc(alias = "SendAsyncRequestWithUserBuffer")]
pub fn send_async_request_with_user_buffer(
    out_event: &mut Handle,
    address: Address,
    size: Size,
    session: Handle,
) -> Result {
    let process = current::process();
    let buffer = lock_buffer(&process, address, size)?;
    let result = send_async(&process, &buffer, session);
    match result {
        Ok(event) => {
            *out_event = event;
            Ok(())
        }
        // The process ends, and its memory with it.
        Err(svc::TERMINATION_REQUESTED) => Err(svc::TERMINATION_REQUESTED),
        Err(error) => {
            let _ = buffer.unlock(&process);
            Err(error)
        }
    }
}

fn send_async(process: &KRef<Process>, buffer: &UserBuffer, session: Handle) -> Result<Handle> {
    let event = Event::new_within_limit(process);
    if let Err(svc::LIMIT_REACHED) = event {
        return Err(svc::LIMIT_REACHED);
    }
    let session: KRef<ClientSession> = process.get(session)?;
    let event = event?;
    let handle = process.add_handle(KernelObject::ReadableEvent(event.clone()))?;
    session.send_async(buffer, event).inspect_err(|_| {
        let _ = process.remove_handle(handle);
    })?;
    Ok(handle)
}

/// Waits for a request or another signal, and receives the request.
#[doc(alias = "ReplyAndReceiveImpl")]
fn receive_next(
    out_index: &mut i32,
    buffer: Option<&UserBuffer>,
    objects: &WaitObjects<'_>,
    timeout: Timeout,
) -> Result {
    loop {
        // A session that the reply has closed ends now, not after the wait.
        slab::destroy_closed();
        let (index, result) = match objects.wait(timeout) {
            Ok(index) => (Some(index), receive_from(objects, index, buffer)),
            Err(failure) if failure.error == svc::TIMED_OUT => return Err(svc::TIMED_OUT),
            Err(failure) => (failure.index, Err(failure.error)),
        };
        if index.is_some() && result == Err(svc::NOT_FOUND) {
            continue;
        }
        *out_index = index_or_none(index);
        return result;
    }
}

fn receive_from(objects: &WaitObjects<'_>, index: usize, buffer: Option<&UserBuffer>) -> Result {
    match objects.get::<ServerSession>(index) {
        Some(session) => session.receive(buffer),
        None => Ok(()),
    }
}

fn answer_and_receive(
    out_index: &mut i32,
    buffer: Option<&UserBuffer>,
    handles: UserPointer<Handle>,
    count: i32,
    reply_target: Handle,
    nanoseconds: i64,
) -> Result {
    let count = handle_count(count)?;
    let thread = current::thread();
    let mut objects = thread.wait_objects();
    open_objects(&mut objects, handles, count)?;
    if reply_target != Handle::INVALID {
        answer(out_index, buffer, reply_target)?;
    }
    receive_next(out_index, buffer, &objects, time::timeout(nanoseconds))
}

// Nothing of this is on the stack anymore while the thread receives a message.
#[inline(never)]
fn answer(out_index: &mut i32, buffer: Option<&UserBuffer>, session: Handle) -> Result {
    let session: KRef<ServerSession> = object(session)?;
    session
        .reply(buffer)
        .inspect_err(|_| *out_index = index_or_none(None))
}

/// Answers a request, waits for the next one and receives it.
#[doc(alias = "ReplyAndReceive")]
pub fn reply_and_receive(
    out_index: &mut i32,
    handles: UserPointer<Handle>,
    count: i32,
    reply_target: Handle,
    nanoseconds: i64,
) -> Result {
    answer_and_receive(out_index, None, handles, count, reply_target, nanoseconds)
}

/// The same with messages in a buffer.
#[doc(alias = "ReplyAndReceiveWithUserBuffer")]
pub fn reply_and_receive_with_user_buffer(
    out_index: &mut i32,
    address: Address,
    size: Size,
    handles: UserPointer<Handle>,
    count: i32,
    reply_target: Handle,
    nanoseconds: i64,
) -> Result {
    with_buffer(address, size, |buffer| {
        answer_and_receive(
            out_index,
            Some(buffer),
            handles,
            count,
            reply_target,
            nanoseconds,
        )
    })
}

/// Makes a call that has its message in the registers behind the handle, before and
/// after it.
fn with_light_message(
    registers: &mut Registers,
    call: impl FnOnce(Handle, &mut Message) -> Result,
) {
    let [handle, words @ ..] = registers;
    let mut message: Message = words.map(|word| word as u32);
    let result = call(Handle(*handle as u32), &mut message);
    *handle = Error::raw_result(result).into();
    *words = message.map(u64::from);
}

/// Sends a small message and waits for the reply.
#[doc(alias = "SendSyncRequestLight")]
pub fn send_sync_request_light(registers: &mut Registers) {
    with_light_message(registers, |session, message| {
        let session: KRef<LightClientSession> = object(session)?;
        session.send(message)
    });
}

/// Answers a small message and waits for the next one.
#[doc(alias = "ReplyAndReceiveLight")]
pub fn reply_and_receive_light(registers: &mut Registers) {
    with_light_message(registers, |session, message| {
        let session: KRef<LightServerSession> = object(session)?;
        session.reply_and_receive(message)
    });
}
