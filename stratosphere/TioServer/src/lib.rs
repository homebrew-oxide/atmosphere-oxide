// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Lets a program on a computer use the files of the SD card.
//!
//! The program connects to the port [`PORT_NAME`] and sends [requests](packet), which two threads
//! answer. So answers can come in another order, but each one has the ID of its request.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod packet;
mod processor;
mod server;

pub use processor::{DIRECTORY_COUNT_MAX, FILE_COUNT_MAX, MOUNT_NAME};
pub use server::{
    DISPATCH_THREAD_COUNT, FileServer, PORT_NAME, REQUEST_BUFFER_SIZE, RequestBuffers,
};
