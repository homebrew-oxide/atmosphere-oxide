// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The packets.

use core::num::NonZeroU32;

use ams_results::htcfs::{
    CONNECTION_FAILURE, INTERNAL_ERROR, INVALID_ARGUMENT, INVALID_HANDLE, INVALID_REQUEST,
    OUT_OF_HANDLE, UNKNOWN_ERROR, UNSUPPORTED_PROTOCOL_VERSION,
};
use ams_results::{Error, Result, fs};
use bytemuck::{Pod, Zeroable};

#[doc(alias = "HtcfsProtocol")]
pub(crate) const PROTOCOL: i16 = 1;

#[doc(alias = "MaxProtocolVersion")]
pub(crate) const MAX_VERSION: i16 = 1;

/// The size of the largest body of a packet. Larger data has its own channel.
#[doc(alias = "MaxPacketBodySize")]
pub(crate) const MAX_BODY_SIZE: usize = 0xE000;

/// Who sends a packet.
#[doc(alias = "PacketCategory")]
pub(crate) mod category {
    pub const REQUEST: u16 = 0;
    pub const RESPONSE: u16 = 1;
}

/// What a packet is about.
#[doc(alias = "PacketType")]
pub(crate) mod kind {
    pub const GET_MAX_PROTOCOL_VERSION: u16 = 0;
    pub const SET_PROTOCOL_VERSION: u16 = 1;
    pub const GET_ENTRY_TYPE: u16 = 16;
    pub const OPEN_FILE: u16 = 32;
    pub const CLOSE_FILE: u16 = 33;
    pub const GET_PRIORITY_FOR_FILE: u16 = 34;
    pub const SET_PRIORITY_FOR_FILE: u16 = 35;
    pub const CREATE_FILE: u16 = 36;
    pub const DELETE_FILE: u16 = 37;
    pub const RENAME_FILE: u16 = 38;
    pub const FILE_EXISTS: u16 = 39;
    pub const READ_FILE: u16 = 40;
    pub const WRITE_FILE: u16 = 41;
    pub const FLUSH_FILE: u16 = 42;
    pub const GET_FILE_TIME_STAMP: u16 = 43;
    pub const GET_FILE_SIZE: u16 = 44;
    pub const SET_FILE_SIZE: u16 = 45;
    pub const READ_FILE_LARGE: u16 = 46;
    pub const WRITE_FILE_LARGE: u16 = 47;
    pub const OPEN_DIRECTORY: u16 = 48;
    pub const CLOSE_DIRECTORY: u16 = 49;
    pub const GET_PRIORITY_FOR_DIRECTORY: u16 = 50;
    pub const SET_PRIORITY_FOR_DIRECTORY: u16 = 51;
    pub const CREATE_DIRECTORY: u16 = 52;
    pub const DELETE_DIRECTORY: u16 = 53;
    pub const RENAME_DIRECTORY: u16 = 54;
    pub const DIRECTORY_EXISTS: u16 = 55;
    pub const READ_DIRECTORY: u16 = 56;
    pub const GET_ENTRY_COUNT: u16 = 57;
    pub const GET_WORKING_DIRECTORY: u16 = 58;
    pub const GET_WORKING_DIRECTORY_SIZE: u16 = 59;
    pub const GET_CASE_SENSITIVE_PATH: u16 = 60;
    pub const GET_DISK_FREE_SPACE: u16 = 61;
    pub const READ_DIRECTORY_LARGE: u16 = 62;
}

/// The start of a packet. The body comes after it.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct Header {
    pub protocol: i16,
    pub version: i16,
    pub category: u16,
    pub kind: u16,
    pub body_size: i64,
    pub params: [i64; 5],
    pub reserved: i64,
}

const _: () = assert!(size_of::<Header>() == Header::SIZE);

impl Header {
    pub const SIZE: usize = 0x40;

    #[doc(alias = "MakeRequestHeader")]
    pub fn request(version: i16, kind: u16, body_size: usize, params: &[i64]) -> Self {
        let mut all = [0; 5];
        all[..params.len()].copy_from_slice(params);
        Self {
            protocol: PROTOCOL,
            version,
            category: category::REQUEST,
            kind,
            body_size: body_size as i64,
            params: all,
            reserved: 0,
        }
    }

    /// Returns whether the computer understood the request.
    pub fn check_status(&self) -> Result {
        check_status(self.params[0])
    }

    /// Returns whether the computer did what the request asked for.
    pub fn check(&self) -> Result {
        self.check_status()?;
        check_native(self.params[1])
    }
}

/// The computer waits for the data of a large write.
pub(crate) const READY: i64 = 6;

#[doc(alias = "HtcfsResult")]
#[doc(alias = "ConvertHtcfsResult")]
pub(crate) fn check_status(value: i64) -> Result {
    match value {
        0 => Ok(()),
        2 => Err(UNSUPPORTED_PROTOCOL_VERSION),
        3 => Err(INVALID_REQUEST),
        4 => Err(INVALID_HANDLE),
        5 => Err(OUT_OF_HANDLE),
        _ => Err(UNKNOWN_ERROR),
    }
}

/// The computer sends results of the console for its own errors.
#[doc(alias = "ConvertNativeResult")]
fn check_native(value: i64) -> Result {
    NonZeroU32::new(value as u32).map_or(Ok(()), |raw| Err(Error::from_raw(raw)))
}

/// Turns an error of the connection into what users of files know.
#[doc(alias = "ConvertToFsResult")]
pub(crate) fn file_error(error: Error) -> Error {
    match error {
        INVALID_ARGUMENT => fs::INVALID_ARGUMENT.error(),
        OUT_OF_HANDLE => fs::OPEN_COUNT_LIMIT,
        error if CONNECTION_FAILURE.contains(error) => fs::TARGET_NOT_FOUND,
        error if INTERNAL_ERROR.contains(error) => fs::INTERNAL.error(),
        error => error,
    }
}
