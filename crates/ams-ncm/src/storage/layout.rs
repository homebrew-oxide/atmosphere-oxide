// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Where the files of contents are. File systems with many files in one directory are slow, so some
//! layouts distribute the files by the hash of their ID.

use ams_fs::PathBuf;
use ams_ncm_types::{ContentId, PlaceHolderId};
use ams_results::Result;

fn hash(id: &[u8; 16]) -> u16 {
    let [low, high, ..] = ams_crypto::sha256(id);
    u16::from_le_bytes([low, high])
}

/// How the files of contents are distributed.
#[doc(alias = "MakeContentPathFunction")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentLayout {
    #[doc(alias = "MakeFlatContentFilePath")]
    Flat,
    #[doc(alias = "MakeSha256HierarchicalContentFilePath_ForFat4KCluster")]
    Fat4kCluster,
    #[doc(alias = "MakeSha256HierarchicalContentFilePath_ForFat16KCluster")]
    Fat16kCluster,
    #[doc(alias = "MakeSha256HierarchicalContentFilePath_ForFat32KCluster")]
    Fat32kCluster,
}

impl ContentLayout {
    /// Returns the path of a content in `directory`, which has no slash at its end.
    pub fn path(self, directory: &str, id: ContentId) -> Result<PathBuf> {
        let hash = hash(&id.0);
        match self {
            Self::Flat => PathBuf::fixed(format_args!("{directory}/{id}.nca")),
            Self::Fat4kCluster => PathBuf::fixed(format_args!(
                "{directory}/{:08X}/{:08X}/{id}.nca",
                hash >> 10 & 0x3F,
                hash >> 4 & 0x3F
            )),
            Self::Fat16kCluster => {
                PathBuf::fixed(format_args!("{directory}/{:08X}/{id}.nca", hash & 0xFF))
            }
            Self::Fat32kCluster => PathBuf::fixed(format_args!(
                "{directory}/{:08X}/{id}.nca",
                hash >> 6 & 0x3FF
            )),
        }
    }

    /// Returns how many levels of directories there are, with the one for all contents.
    #[doc(alias = "GetHierarchicalContentDirectoryDepth")]
    pub const fn depth(self) -> usize {
        match self {
            Self::Flat => 1,
            Self::Fat16kCluster | Self::Fat32kCluster => 2,
            Self::Fat4kCluster => 3,
        }
    }
}

/// How the files of placeholders are distributed.
#[doc(alias = "MakePlaceHolderPathFunction")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceHolderLayout {
    #[doc(alias = "MakeFlatPlaceHolderFilePath")]
    Flat,
    #[doc(alias = "MakeSha256HierarchicalPlaceHolderFilePath_ForFat16KCluster")]
    Fat16kCluster,
}

impl PlaceHolderLayout {
    /// Returns the path of a placeholder in `directory`, which has no slash at its end.
    pub fn path(self, directory: &str, id: PlaceHolderId) -> Result<PathBuf> {
        match self {
            Self::Flat => PathBuf::fixed(format_args!("{directory}/{id}.nca")),
            Self::Fat16kCluster => PathBuf::fixed(format_args!(
                "{directory}/{:08X}/{id}.nca",
                hash(&id.0) & 0xFF
            )),
        }
    }

    /// Returns how many levels of directories there are, with the one for all placeholders.
    #[doc(alias = "GetHierarchicalPlaceHolderDirectoryDepth")]
    pub const fn depth(self) -> usize {
        match self {
            Self::Flat => 1,
            Self::Fat16kCluster => 2,
        }
    }
}
