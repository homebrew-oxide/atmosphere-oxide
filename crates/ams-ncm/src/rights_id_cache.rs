// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;

use ams_ncm_types::ContentId;
use ams_os::Mutex;

use crate::RightsId;

const MAX_ENTRIES: usize = 0x80;

struct Entry {
    content_id: ContentId,
    rights_id: RightsId,
    last_access: u64,
}

struct Entries {
    list: Vec<Entry>,
    next_access: u64,
}

impl Entries {
    fn access(&mut self) -> u64 {
        self.next_access += 1;
        self.next_access
    }
}

/// Remembers the tickets of contents, because the file system service has to read each content for
/// them.
pub struct RightsIdCache(Mutex<Entries>);

impl RightsIdCache {
    pub const fn new() -> Self {
        Self(Mutex::new(Entries {
            list: Vec::new(),
            next_access: 0,
        }))
    }

    pub fn invalidate(&self) {
        self.0.lock().list.clear();
    }

    pub fn find(&self, content_id: ContentId) -> Option<RightsId> {
        let mut entries = self.0.lock();
        let access = entries.access();
        let entry = entries
            .list
            .iter_mut()
            .find(|entry| entry.content_id == content_id)?;
        entry.last_access = access;
        Some(entry.rights_id)
    }

    /// Replaces the entry that nobody used for the longest time if there is no room.
    pub fn store(&self, content_id: ContentId, rights_id: RightsId) {
        let mut entries = self.0.lock();
        let new = Entry {
            content_id,
            rights_id,
            last_access: entries.access(),
        };
        let list = &mut entries.list;
        let known = list.iter().position(|entry| entry.content_id == content_id);
        let index = known.or_else(|| {
            let is_full = list.len() == MAX_ENTRIES || list.try_reserve(1).is_err();
            let oldest = (0..list.len()).min_by_key(|&index| list[index].last_access);
            oldest.filter(|_| is_full)
        });
        match index {
            Some(index) => list[index] = new,
            None if list.len() < list.capacity() => list.push(new),
            None => {}
        }
    }
}

impl Default for RightsIdCache {
    fn default() -> Self {
        Self::new()
    }
}

impl core::fmt::Debug for RightsIdCache {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RightsIdCache").finish_non_exhaustive()
    }
}
