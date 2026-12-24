// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;

use ams_crypto::constant_time_eq;
use ams_fs::RightsId;
use ams_os::Mutex;
use ams_results::{Result, fs};
use ams_spl::AccessKey;

/// The title keys that the ticket service gave to the file system service.
#[derive(Debug, Default)]
pub struct ExternalKeyManager(Mutex<Vec<(RightsId, AccessKey)>>);

impl ExternalKeyManager {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// Adds a key. Contents that have one already keep it, and it must be the same.
    pub fn register(&self, rights_id: RightsId, access_key: AccessKey) -> Result {
        let mut keys = self.0.lock();
        if let Some(existing) = find(&keys, rights_id) {
            return match constant_time_eq(&existing.0, &access_key.0) {
                true => Ok(()),
                false => Err(fs::NCA_EXTERNAL_KEY_INCONSISTENT),
            };
        }
        keys.try_reserve(1)
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED)?;
        keys.push((rights_id, access_key));
        Ok(())
    }

    /// Forgets a key, if there is one.
    pub fn unregister(&self, rights_id: RightsId) {
        self.0.lock().retain(|(id, _)| *id != rights_id);
    }

    pub fn unregister_all(&self) {
        *self.0.lock() = Vec::new();
    }

    /// Whether any content has this key.
    pub fn is_available_access_key(&self, access_key: &AccessKey) -> bool {
        (self.0.lock().iter()).any(|(_, key)| constant_time_eq(&key.0, &access_key.0))
    }

    pub fn find(&self, rights_id: RightsId) -> Result<AccessKey> {
        find(&self.0.lock(), rights_id).ok_or(fs::NCA_EXTERNAL_KEY_UNREGISTERED)
    }
}

fn find(keys: &[(RightsId, AccessKey)], rights_id: RightsId) -> Option<AccessKey> {
    keys.iter()
        .find(|(id, _)| *id == rights_id)
        .map(|(_, key)| *key)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: RightsId = RightsId([1; 16]);
    const SECOND: RightsId = RightsId([2; 16]);

    #[test]
    fn keys_do_not_change() {
        let keys = ExternalKeyManager::new();
        assert_eq!(keys.find(FIRST), Err(fs::NCA_EXTERNAL_KEY_UNREGISTERED));

        keys.register(FIRST, AccessKey([3; 16])).unwrap();
        keys.register(SECOND, AccessKey([4; 16])).unwrap();
        keys.register(FIRST, AccessKey([3; 16])).unwrap();
        assert_eq!(
            keys.register(FIRST, AccessKey([4; 16])),
            Err(fs::NCA_EXTERNAL_KEY_INCONSISTENT)
        );
        assert_eq!(keys.find(FIRST), Ok(AccessKey([3; 16])));
        assert!(keys.is_available_access_key(&AccessKey([4; 16])));

        keys.unregister(SECOND);
        keys.unregister(SECOND);
        assert!(!keys.is_available_access_key(&AccessKey([4; 16])));
        assert_eq!(keys.find(SECOND), Err(fs::NCA_EXTERNAL_KEY_UNREGISTERED));

        keys.unregister_all();
        keys.register(FIRST, AccessKey([4; 16])).unwrap();
        assert_eq!(keys.find(FIRST), Ok(AccessKey([4; 16])));
    }
}
