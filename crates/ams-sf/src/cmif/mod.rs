// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The common protocol of services.

mod client;
mod control;
pub(crate) mod domain;
mod server;

pub use client::send;
pub(crate) use client::{
    clone_object, close, close_object, convert_to_domain, copy_from_current_domain,
    query_pointer_buffer_size,
};
pub use server::Call;
pub(crate) use server::{Closing, Host, Reception, Target};

use bytemuck::{Pod, Zeroable};

/// Type of a message.
pub(crate) mod command_type {
    pub const CLOSE: u16 = 2;
    pub const REQUEST: u16 = 4;
    pub const CONTROL: u16 = 5;
    pub const REQUEST_WITH_CONTEXT: u16 = 6;
    pub const CONTROL_WITH_CONTEXT: u16 = 7;
}

/// The alignment of the headers in a message. The raw data has room for it.
const ALIGNMENT: usize = 0x10;

/// The size of each header.
const HEADER_SIZE: usize = 0x10;

const IN_MAGIC: u32 = u32::from_le_bytes(*b"SFCI");
const OUT_MAGIC: u32 = u32::from_le_bytes(*b"SFCO");

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "CmifInHeader")]
struct InHeader {
    magic: u32,
    version: u32,
    command_id: u32,
    token: u32,
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "CmifOutHeader")]
struct OutHeader {
    magic: u32,
    version: u32,
    result: u32,
    token: u32,
}

/// What a request to a domain does.
mod domain_request {
    pub const SEND_MESSAGE: u8 = 1;
    pub const CLOSE: u8 = 2;
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "CmifDomainInHeader")]
struct DomainInHeader {
    kind: u8,
    object_count: u8,
    data_size: u16,
    object_id: u32,
    reserved: u32,
    token: u32,
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "CmifDomainOutHeader")]
struct DomainOutHeader {
    object_count: u32,
    reserved: [u32; 3],
}

const _: () = {
    assert!(size_of::<InHeader>() == HEADER_SIZE);
    assert!(size_of::<OutHeader>() == HEADER_SIZE);
    assert!(size_of::<DomainInHeader>() == HEADER_SIZE);
    assert!(size_of::<DomainOutHeader>() == HEADER_SIZE);
};
