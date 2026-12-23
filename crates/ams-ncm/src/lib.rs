// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The contents of programs: where they are, what belongs together, and how they get installed.
//!
//! - [`RemoteContentManager`] is a session with the service `ncm`. It opens a [`ContentStorage`]
//!   with the files and a [`ContentMetaDatabase`] about them.
//! - [`interface`] has the commands of the service.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod info;
pub mod interface;
mod memory_report;
mod path;
mod remote;
mod traits;

pub use info::{ContentInfo, ContentMetaAttributes, ContentMetaInfo, RightsId};
pub use memory_report::{MemoryReport, MemoryResourceState};
pub use path::Path;
pub use remote::{RemoteContentManager, RemoteContentMetaDatabase, RemoteContentStorage};
pub use traits::{ContentManager, ContentMetaDatabase, ContentStorage, ListCount};
