// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Installations.
//!
//! An [`InstallTask`] prepares everything that a package has, writes it to placeholders, and turns
//! them into contents at the end. Its [`InstallTaskData`] can be in a file, so that it can go on
//! after a restart. What the package is depends on the [`InstallSource`].

mod data;
mod package;
mod system_update;
mod task;

use ams_ncm_types::{ContentId, ContentMetaKey, StorageId, open_enums};
use ams_results::{Error, Result};
use ams_util::TimeSpan;
use bytemuck::{Pod, Zeroable};

pub use data::{FileInstallTaskData, InstallTaskData, MemoryInstallTaskData};
pub use package::{PackageBuffer, PackageInstallTask, PackageSource};
pub use system_update::{PackageSystemUpdateTask, SystemUpdateOptions, SystemUpdateSource};
pub use task::{InstallSource, InstallTask, InstallTaskOptions, PlaceHolderWriter};

use crate::meta::Digest;

open_enums! {
    /// How far an installation is.
    pub struct InstallProgressState(u8) {
        NOT_PREPARED = 0,
        DATA_PREPARED = 1,
        PREPARED = 2,
        DOWNLOADED = 3,
        COMMITTED = 4,
        FATAL = 5,
    }

    /// Whether a console has to start again to use a system update.
    pub struct SystemUpdateTaskApplyInfo(u8) {
        UNKNOWN = 0,
        REQUIRE_REBOOT = 1,
        REQUIRE_NO_REBOOT = 2,
    }

    /// Which content metas a list has.
    pub struct ListContentMetaKeyFilter(u8) {
        ALL = 0,
        COMMITTED = 1,
        NOT_COMMITTED = 2,
    }
}

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct InstallConfig: u32 {
        const SYSTEM_UPDATE = 1 << 2;
        /// Also installs what only consoles with an exFAT driver have.
        const REQUIRES_EX_FAT_DRIVER = 1 << 3;
        /// Does not look for the tickets that contents need.
        const IGNORE_TICKET = 1 << 4;
    }
}

/// How far an installation is, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct InstallProgress {
    pub state: InstallProgressState,
    padding: [u8; 3],
    raw_last_result: u32,
    pub installed_size: i64,
    pub total_size: i64,
}

impl InstallProgress {
    pub const fn new(state: InstallProgressState) -> Self {
        Self {
            state,
            padding: [0; 3],
            raw_last_result: 0,
            installed_size: 0,
            total_size: 0,
        }
    }

    pub const fn last_result(&self) -> Result {
        Error::check(self.raw_last_result)
    }

    pub const fn set_last_result(&mut self, result: Result) {
        self.raw_last_result = Error::raw_result(result);
    }
}

/// How fast an installation is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InstallThroughput {
    pub installed: i64,
    pub elapsed_time: TimeSpan,
}

/// The space that an installation takes on a storage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct InstallTaskOccupiedSize {
    pub key: ContentMetaKey,
    pub size: i64,
    pub storage_id: StorageId,
    reserved: [u8; 7],
}

/// Where the content meta is that an installation starts with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct InstallContentMetaInfo {
    pub content_id: ContentId,
    pub content_size: i64,
    key: ContentMetaKey,
    raw_verify_digest: u8,
    raw_has_key: u8,
    digest: Digest,
    padding: [u8; 6],
}

impl InstallContentMetaInfo {
    #[doc(alias = "MakeUnverifiable")]
    pub fn new(content_id: ContentId, content_size: i64, key: Option<ContentMetaKey>) -> Self {
        Self {
            content_id,
            content_size,
            key: key.unwrap_or_default(),
            raw_has_key: key.is_some().into(),
            ..Self::zeroed()
        }
    }

    /// Describes a content that must have this hash.
    #[doc(alias = "MakeVerifiable")]
    pub fn verifiable(
        content_id: ContentId,
        content_size: i64,
        key: ContentMetaKey,
        digest: Digest,
    ) -> Self {
        Self {
            raw_verify_digest: 1,
            digest,
            ..Self::new(content_id, content_size, Some(key))
        }
    }

    pub fn key(&self) -> Option<ContentMetaKey> {
        (self.raw_has_key != 0).then_some(self.key)
    }

    /// Returns the hash if somebody knows it.
    pub fn digest(&self) -> Option<Digest> {
        (self.raw_verify_digest != 0).then_some(self.digest)
    }
}

const _: () = {
    assert!(size_of::<InstallProgress>() == 0x18);
    assert!(size_of::<InstallTaskOccupiedSize>() == 0x20);
    assert!(size_of::<InstallContentMetaInfo>() == 0x50);
};
