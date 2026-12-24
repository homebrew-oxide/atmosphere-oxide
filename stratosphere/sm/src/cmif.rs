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
    /// Requests with a context can have anything in the other bits.
    pub const KNOWN_BITS: u32 = 0x8000_3FFF;
}

/// The special header for a process ID and no handles.
const PROCESS_ID_ONLY: u32 = 1;
/// The special header for one moved handle.
const ONE_MOVED_HANDLE: u32 = 0x20;

const REPLY_MAGIC: u32 = u32::from_le_bytes(*b"SFCO");

/// Answers a request with the methods of `service`.
///
/// Returns the handle for the client. Any other request than the known ones is
/// [`tipc::INVALID_METHOD`].
#[doc(alias = "ProcessDefaultServiceCommand")]
pub fn answer(
    service: &dyn IUserInterface,
    message: MessageBuffer<'_>,
) -> Result<Option<OwnedHandle>> {
    match message.header().tag() {
        // There is only one control request that makes sense here, the one for the size of the
        // pointer buffer. It is zero.
        tag::CONTROL | tag::CONTROL_WITH_CONTEXT => {
            message.write(0, &[0, 7, 0, 0, REPLY_MAGIC, 0, 0, 0, 0]);
            return Ok(None);
        }
        tag::REQUEST | tag::REQUEST_WITH_CONTEXT => {}
        _ => return Err(tipc::INVALID_METHOD),
    }
    // None of the requests has a descriptor.
    if message.get_u32(0) >> 16 != 0 {
        return Err(tipc::INVALID_METHOD);
    }

    let mut sizes = message.get_u32(1);
    if message.header().tag() == tag::REQUEST_WITH_CONTEXT {
        sizes &= sizes::KNOWN_BITS;
    }
    let name = || ServiceName(message.get_u64(8).to_le_bytes());
    match sizes {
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
                result => return Ok(reply_with_handle(message, result)),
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
            return Ok(reply_with_handle(message, result));
        }
        _ => return Err(tipc::INVALID_METHOD),
    }
    Ok(None)
}

fn reply_with_handle(
    message: MessageBuffer<'_>,
    result: Result<OutMoveHandle>,
) -> Option<OwnedHandle> {
    let (handle, result) = match result {
        Ok(OutMoveHandle(handle)) => (handle, Ok(())),
        Err(error) => (None, Err(error)),
    };
    let result = Error::raw_result(result);
    let reply = [
        0,
        0x8000_0004,
        ONE_MOVED_HANDLE,
        // The server puts the handle here.
        Handle::INVALID.0,
        REPLY_MAGIC,
        0,
        result,
        0,
    ];
    message.write(0, &reply);
    handle
}
