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

mod hash;
mod info;
pub mod interface;
mod memory_report;
pub mod meta;
mod path;
mod remote;
mod size;
mod traits;

pub use info::{ContentInfo, ContentMetaAttributes, ContentMetaInfo, RightsId};
pub use memory_report::{MemoryReport, MemoryResourceState};
pub use path::Path;
pub use remote::{RemoteContentManager, RemoteContentMetaDatabase, RemoteContentStorage};
pub use size::{
    MAX_CLUSTER_SIZE, calculate_required_size, calculate_required_size_for_extension,
    estimate_required_size,
};
pub use traits::{ContentManager, ContentMetaDatabase, ContentStorage, ListCount};
