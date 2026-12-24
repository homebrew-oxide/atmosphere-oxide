// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The location resolver, which knows the paths of programs and data.
//!
//! - [`LocationResolverManager`] is a session with the service `lr`. It opens the resolvers.
//! - [`interface`] has the commands of the service.
//! - [`LocationResolverManagerService`] serves them.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod add_on_content;
mod client;
pub mod interface;
mod manager;
mod registered;
mod registry;
mod resolver;

pub use ams_ncm::Path;
pub use client::{
    AddOnContentLocationResolver, LocationResolver, LocationResolverManager,
    RegisteredLocationResolver,
};
pub use manager::{LocationResolverManagerService, ResolverPools};
