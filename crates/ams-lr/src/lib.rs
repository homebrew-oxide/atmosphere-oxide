// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The location resolver, which knows the paths of programs and data.
//!
//! - [`LocationResolverManager`] is a session with the service `lr`. It opens the resolvers.
//! - [`interface`] has the commands of the service.

#![no_std]
#![forbid(unsafe_code)]

mod client;
pub mod interface;

pub use ams_ncm::Path;
pub use client::{
    AddOnContentLocationResolver, LocationResolver, LocationResolverManager,
    RegisteredLocationResolver,
};
