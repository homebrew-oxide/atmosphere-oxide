// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The part of haze that does not need the console: an MTP responder that shares one storage.
//!
//! A [`Responder`] talks to the computer through a [`Transport`] and reads and writes through a
//! [`FileSystem`].

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod android_operations;
mod data;
mod database;
mod fs;
mod heap;
mod mtp_operations;
pub mod ptp;
mod ptp_operations;
mod responder;
mod screen;

pub use data::Transport;
pub use fs::{DIRECTORY_READ_SIZE, EntryType, FileSystem, OpenMode};
pub use heap::{HeapUsage, heap_block_size};
pub use responder::{
    BUFFER_SIZE, DeviceProperties, INTERFACE_CLASS, INTERFACE_PROTOCOL, INTERFACE_SUBCLASS,
    Responder, STORAGE_ID_SD_CARD, USB_PRODUCT_ID, USB_VENDOR_ID,
};
pub use screen::screen;

/// Why the responder has to end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The user or the system wants the program to end.
    Requested,
    /// The program is in the background.
    FocusLost,
}

/// Why a request failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Stop(Stop),
    /// A result of the file system. The session stays open.
    Fs,
    /// The transfer failed, or the computer is not connected.
    Io,
    EndOfTransmission,
    UnknownRequestType,
    SessionNotOpen,
    OutOfMemory,
    InvalidObjectId,
    InvalidStorageId,
    OperationNotSupported,
    UnknownPropertyCode,
    InvalidPropertyValue,
    InvalidArgument,
    GroupSpecified,
    DepthSpecified,
}

pub type Result<T, E = Error> = core::result::Result<T, E>;
