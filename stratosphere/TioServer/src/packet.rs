// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the computer sends and gets.
//!
//! Every request has a [`RequestHeader`] and a body, and every answer a [`ResponseHeader`] and a
//! body. The bodies of requests start with the parameters below. Paths and data come after them.

use ams_fs::{
    CreateOption, DirectoryEntryType, FileTimeStamp, OpenDirectoryMode, OpenMode, ReadOption,
    WriteOption,
};
use ams_ncm_types::open_enums;
use bytemuck::{Pod, Zeroable};

open_enums! {
    /// What a request is for.
    pub struct PacketType(u32) {
        /// Mounts the SD card. Answers with a description of the server in JSON, unless the card is
        /// mounted already.
        CONNECT = 0,
        /// Closes everything and unmounts the SD card.
        DISCONNECT = 1,

        CREATE_DIRECTORY = 500,
        DELETE_DIRECTORY = 501,
        DELETE_DIRECTORY_RECURSIVELY = 502,
        OPEN_DIRECTORY = 503,
        CLOSE_DIRECTORY = 504,
        RENAME_DIRECTORY = 505,
        CREATE_FILE = 506,
        DELETE_FILE = 507,
        OPEN_FILE = 508,
        FLUSH_FILE = 509,
        CLOSE_FILE = 510,
        RENAME_FILE = 511,
        READ_FILE = 512,
        WRITE_FILE = 513,
        GET_ENTRY_TYPE = 514,
        READ_DIRECTORY = 515,
        GET_FILE_SIZE = 516,
        SET_FILE_SIZE = 517,
        GET_TOTAL_SPACE_SIZE = 518,
        GET_FREE_SPACE_SIZE = 519,

        /// Answers with a [`Stat`].
        STAT = 1000,
        /// Answers with a [`ListHeader`] and all entries of a directory.
        LIST_DIRECTORY = 1001,
    }
}

#[doc(alias = "FileServerRequestHeader")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct RequestHeader {
    pub request_id: u64,
    pub packet_type: PacketType,
    pub body_size: u32,
}

impl RequestHeader {
    pub(crate) const EMPTY: Self = Self {
        request_id: 0,
        packet_type: PacketType::CONNECT,
        body_size: 0,
    };
}

#[doc(alias = "FileServerResponseHeader")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ResponseHeader {
    /// The ID of the request.
    pub request_id: u64,
    /// The code of the error, or zero.
    pub result: u32,
    pub body_size: u32,
}

const _: () = assert!(size_of::<RequestHeader>() == 0x10);
const _: () = assert!(size_of::<ResponseHeader>() == 0x10);

#[doc(alias = "OpenDirectoryParam")]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct OpenDirectoryParams {
    pub path_len: u32,
    pub mode: OpenDirectoryMode,
}

const _: () = assert!(size_of::<OpenDirectoryParams>() == 0x8);

/// The lengths of two paths that come one after the other.
#[doc(alias("RenameDirectoryParam", "RenameFileParam"))]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct RenameParams {
    pub old_len: u32,
    pub new_len: u32,
}

#[doc(alias = "CreateFileParam")]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct CreateFileParams {
    pub size: i64,
    pub path_len: u32,
    pub option: CreateOption,
}

const _: () = assert!(size_of::<CreateFileParams>() == 0x10);

#[doc(alias = "OpenFileParam")]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct OpenFileParams {
    pub path_len: u32,
    pub mode: OpenMode,
}

const _: () = assert!(size_of::<OpenFileParams>() == 0x8);

#[doc(alias = "ReadFileParam")]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct ReadFileParams {
    pub handle: u64,
    pub offset: i64,
    pub size: u64,
    /// The server ignores it.
    pub option: ReadOption,
    pub padding: u32,
}

const _: () = assert!(size_of::<ReadFileParams>() == 0x20);

#[doc(alias = "WriteFileParam")]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct WriteFileParams {
    pub handle: u64,
    pub offset: i64,
    pub size: u64,
    pub option: WriteOption,
    pub padding: u32,
}

const _: () = assert!(size_of::<WriteFileParams>() == 0x20);

#[doc(alias = "ReadDirectoryParam")]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct ReadDirectoryParams {
    pub handle: u64,
    pub count: i64,
}

#[doc(alias = "SetFileSizeParam")]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct SetFileSizeParams {
    pub handle: u64,
    pub size: i64,
}

/// What an entry is. Directories only have the type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct Stat {
    pub entry_type: DirectoryEntryType,
    pub padding: u32,
    /// Zero if someone else has the file open.
    pub file_size: i64,
    pub time_stamp: FileTimeStamp,
}

const _: () = assert!(size_of::<Stat>() == 0x30);

/// Comes before the entries of a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ListHeader {
    pub count: i64,
    /// The size of all entries.
    pub size: u64,
}

const _: () = assert!(size_of::<ListHeader>() == 0x10);
