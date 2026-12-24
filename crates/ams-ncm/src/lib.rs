// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The contents of programs: where they are, what belongs together, and how they get installed.
//!
//! - [`RemoteContentManager`] is a session with the service `ncm`. It opens a [`ContentStorage`]
//!   with the files and a [`ContentMetaDatabase`] about them.
//! - [`interface`] has the commands of the service.
//! - [`LocalContentManager`] is what the service does, and [`ContentManagerService`] serves it.

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;

mod builder;
pub mod database;
mod files;
mod hash;
mod info;
pub mod install;
mod integrated_list;
pub mod interface;
mod manager;
mod memory;
mod memory_report;
pub mod meta;
mod path;
mod platform;
mod remote;
mod remote_platform;
mod rights_id_cache;
mod root;
mod select;
mod service;
mod size;
pub mod storage;
mod traits;

pub use builder::{ContentMetaDatabaseBuilder, list_application_package};
pub use info::{ContentInfo, ContentMetaAttributes, ContentMetaInfo, RightsId};
pub use manager::{
    ContentManagerConfig, ContentMetaHeaps, LocalContentManager, StoragePlatform,
    SystemSaveDataInfo,
};
pub use memory::{ContentMetaHeap, HeapState};
pub use memory_report::{MemoryReport, MemoryResourceState};
pub use path::Path;
pub use platform::Platform;
pub use remote::{RemoteContentManager, RemoteContentMetaDatabase, RemoteContentStorage};
pub use remote_platform::RemotePlatform;
pub use rights_id_cache::RightsIdCache;
pub use root::ContentRoot;
pub use select::{select_downloadable_storage, select_patch_storage, storage_list};
pub use service::{ContentManagerService, ServicePools};
pub use size::{
    MAX_CLUSTER_SIZE, calculate_required_size, calculate_required_size_for_extension,
    estimate_required_size,
};
pub use traits::{ContentManager, ContentMetaDatabase, ContentStorage, ListCount};
