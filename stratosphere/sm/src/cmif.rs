// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The commands of the service manager in the protocol from before system version 12.0.0.
//!
//! The system itself only kept `RegisterClient` and `GetServiceHandle`. Homebrew needs the others
//! too.

use ams_results::{Error, Result, tipc};
use ams_sf::{ClientProcessId, OutMoveHandle};
use ams_sm::{IUserInterface, ServiceName};
use ams_svc_user::ipc::MessageBuffer;
use ams_svc_user::{Handle, OwnedHandle};

/// The number of words in the longest request that can wait.
pub const MAX_DEFERRED_WORDS: usize = 12;

mod tag {
    pub const REQUEST: u16 = 4;
    pub const CONTROL: u16 = 5;
    pub const REQUEST_WITH_CONTEXT: u16 = 6;
    pub const CONTROL_WITH_CONTEXT: u16 = 7;
}

/// The second word of the header, with the number of raw words.
mod sizes {
    /// This one also says that there is a special header, for the process ID.
    pub const WITH_PROCESS_ID: u32 = 0x8000_000A;
    pub const WITH_NAME: u32 = 0xA;
    pub const REGISTER_SERVICE: u32 = 0xC;
}

/// The special header for a process ID and no handles.
const PROCESS_ID_ONLY: u32 = 1;
/// The special header for one moved handle.
const ONE_MOVED_HANDLE: u32 = 0x20;

const REPLY_MAGIC: u32 = u32::from_le_bytes(*b"SFCO");

/// Answers a request with the methods of `service`.
///
/// Any other request than the known ones is [`tipc::INVALID_METHOD`]. If the result is
/// [`tipc::REQUEST_DEFERRED`], the message still is the request.
#[doc(alias = "ProcessDefaultServiceCommand")]
pub fn answer(service: &dyn IUserInterface, message: MessageBuffer<'_>) -> Result {
    match message.header().tag() {
        // There is only one control request that makes sense here, the one for the size of the
        // pointer buffer. It is zero.
        tag::CONTROL | tag::CONTROL_WITH_CONTEXT => {
            message.write(0, &[0, 7, 0, 0, REPLY_MAGIC, 0, 0, 0, 0]);
            return Ok(());
        }
        tag::REQUEST | tag::REQUEST_WITH_CONTEXT => {}
        _ => return Err(tipc::INVALID_METHOD),
    }
    // None of the requests has a descriptor.
    if message.get_u32(0) >> 16 != 0 {
        return Err(tipc::INVALID_METHOD);
    }

    let name = || ServiceName(message.get_u64(8).to_le_bytes());
    match message.get_u32(1) {
        sizes::WITH_PROCESS_ID if message.get_u32(2) == PROCESS_ID_ONLY => {
            let client = ClientProcessId(message.get_u64(3));
            match message.get_u32(10) {
                0 => service.register_client(client)?,
                4 => service.detach_client(client)?,
                _ => return Err(tipc::INVALID_METHOD),
            }
            message.write(0, &[0, 6, 0, 0, REPLY_MAGIC, 0, 0, 0]);
        }
        sizes::WITH_NAME => match message.get_u32(6) {
            1 => match service.get_service(name()) {
                Err(tipc::REQUEST_DEFERRED) => return Err(tipc::REQUEST_DEFERRED),
                result => reply_with_handle(message, result),
            },
            3 => {
                let result = Error::raw_result(service.unregister_service(name()));
                message.write(0, &[0, 8, 0, 0, REPLY_MAGIC, 0, result, 0, 0, 0]);
            }
            _ => return Err(tipc::INVALID_METHOD),
        },
        sizes::REGISTER_SERVICE if message.get_u32(6) == 2 => {
            let is_light = message.get_u32(10) & 1 != 0;
            let max_sessions = message.get_u32(11);
            let result = service.register_service(name(), max_sessions, is_light);
            reply_with_handle(message, result);
        }
        _ => return Err(tipc::INVALID_METHOD),
    }
    Ok(())
}

fn reply_with_handle(message: MessageBuffer<'_>, result: Result<OutMoveHandle>) {
    let (handle, result) = match result {
        Ok(OutMoveHandle(handle)) => (handle, Ok(())),
        Err(error) => (None, Err(error)),
    };
    // The kernel moves the handle to the client.
    let handle = handle.map_or(Handle::INVALID, OwnedHandle::into_raw);
    let result = Error::raw_result(result);
    let reply = [
        0,
        0x8000_0004,
        ONE_MOVED_HANDLE,
        handle.0,
        REPLY_MAGIC,
        0,
        result,
        0,
    ];
    message.write(0, &reply);
}
