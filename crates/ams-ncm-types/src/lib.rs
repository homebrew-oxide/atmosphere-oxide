// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! IDs of programs, contents and storages.
//!
//! These types are apart from the content manager because the file system, the loader and many other
//! modules need them too. All of them are plain bytes that travel in messages. An ID of a more
//! special kind converts into the general one with `into()`, for example a [`SystemProgramId`] into a
//! [`ProgramId`].

#![no_std]
#![forbid(unsafe_code)]

// The derives in `open_enums!` need a path that is the same here and in other crates.
extern crate self as ams_ncm_types;

mod content;
mod ids;
mod macros;
mod meta;
mod storage;

pub use content::{ContentId, ContentType, PlaceHolderId};
pub use ids::*;
pub use meta::{
    ApplicationContentMetaKey, ContentInstallType, ContentMetaKey, ContentMetaPlatform,
    ContentMetaType, StorageContentMetaKey,
};
pub use storage::{ProgramLocation, StorageId};

/// What the macros use.
#[doc(hidden)]
pub mod __private {
    pub use ams_sf::values;
    pub use bytemuck;
}
