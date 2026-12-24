// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::types::{HashKey, ProfileMetadata};

pub(crate) struct ImportingProfile {
    pub profile: HashKey,
    /// Whether the old metadata does not have this revision of the profile.
    pub is_new: bool,
    /// Whether the client still has to send the profile.
    is_missing: bool,
}

/// What a client has imported since the last commit.
#[doc(alias = "ProfileImporter")]
pub(crate) struct Import {
    /// The metadata from before the import.
    old_metadata: Option<Box<ProfileMetadata>>,
    /// The profiles of the new metadata, once the client has sent it.
    profiles: Option<Vec<ImportingProfile>>,
}

impl Import {
    pub fn new(old_metadata: Option<Box<ProfileMetadata>>) -> Self {
        Self {
            old_metadata,
            profiles: None,
        }
    }

    pub fn has_profile(&self, profile: HashKey, revision: HashKey) -> bool {
        let metadata = self.old_metadata.as_ref();
        metadata.is_some_and(|metadata| metadata.contains(profile, revision))
    }

    #[doc(alias = "CanImportMetadata")]
    pub fn has_metadata(&self) -> bool {
        self.profiles.is_some()
    }

    pub fn import_metadata(&mut self, metadata: &ProfileMetadata) {
        let profiles = metadata.entries().iter().map(|entry| {
            let is_new = !self.has_profile(entry.profile, entry.revision);
            ImportingProfile {
                profile: entry.profile,
                is_new,
                is_missing: is_new,
            }
        });
        self.profiles = Some(profiles.collect());
    }

    /// Returns the profiles of the new metadata.
    pub fn profiles(&self) -> &[ImportingProfile] {
        self.profiles.as_deref().unwrap_or_default()
    }

    #[doc(alias = "CanImportProfile")]
    pub fn is_missing(&self, profile: HashKey) -> bool {
        let mut profiles = self.profiles().iter();
        profiles
            .find(|importing| importing.profile == profile)
            .is_some_and(|importing| importing.is_missing)
    }

    #[doc(alias = "OnImportProfile")]
    pub fn mark_as_imported(&mut self, profile: HashKey) {
        let mut profiles = self.profiles.iter_mut().flatten();
        if let Some(importing) = profiles.find(|importing| importing.profile == profile) {
            importing.is_missing = false;
        }
    }

    /// Returns whether the client has sent everything.
    #[doc(alias = "CanCommit")]
    pub fn is_complete(&self) -> bool {
        self.has_metadata() && !self.profiles().iter().any(|profile| profile.is_missing)
    }

    /// Returns the profiles of the old metadata that the new metadata does not have.
    #[doc(alias = "CleanupOrphanedProfiles")]
    pub fn orphans(&self) -> impl Iterator<Item = HashKey> {
        let entries = self.old_metadata.iter().flat_map(|old| old.entries());
        entries.map(|entry| entry.profile).filter(|&profile| {
            let mut profiles = self.profiles().iter();
            !profiles.any(|importing| importing.profile == profile)
        })
    }
}
