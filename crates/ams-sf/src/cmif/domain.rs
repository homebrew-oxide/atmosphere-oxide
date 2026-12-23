// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sessions that have several objects.

use ams_results::{Result, sf};

use crate::interface::Cmif;
use crate::object::AnyObject;

/// The index of a domain of a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DomainId(u16);

/// The end of the list of free entries.
const NONE: u16 = u16::MAX;

/// The number of sessions of a domain whose objects are going away.
const CLOSING: u16 = u16::MAX;

#[derive(Debug)]
struct Entry {
    /// The domain that uses the entry.
    owner: Option<DomainId>,
    object: Option<AnyObject<Cmif>>,
    /// The next free entry, if this one is free.
    next: u16,
}

/// The domains of a server and their objects.
///
/// All domains share the entries. The ID of an object is the index of its entry plus one.
#[derive(Debug)]
#[doc(alias = "ServerDomainManager")]
pub(crate) struct Domains<const DOMAINS: usize, const OBJECTS: usize> {
    /// The number of sessions for each domain.
    sessions: [u16; DOMAINS],
    entries: [Entry; OBJECTS],
    free: u16,
}

impl<const DOMAINS: usize, const OBJECTS: usize> Domains<DOMAINS, OBJECTS> {
    pub const fn new() -> Self {
        assert!(DOMAINS < NONE as usize && OBJECTS < NONE as usize);
        assert!(
            (DOMAINS == 0) == (OBJECTS == 0),
            "domains need objects, and objects need domains"
        );
        let mut entries = [const {
            Entry {
                owner: None,
                object: None,
                next: NONE,
            }
        }; OBJECTS];
        let mut index = 0;
        while index + 1 < OBJECTS {
            entries[index].next = index as u16 + 1;
            index += 1;
        }
        Self {
            sessions: [0; DOMAINS],
            entries,
            free: if OBJECTS == 0 { NONE } else { 0 },
        }
    }

    /// Creates a domain with one session.
    #[doc(alias = "AllocateDomainServiceObject")]
    pub fn create(&mut self) -> Option<DomainId> {
        let index = self.sessions.iter().position(|&sessions| sessions == 0)?;
        self.sessions[index] = 1;
        Some(DomainId(index as u16))
    }

    /// Adds a session to a domain.
    pub fn retain(&mut self, domain: DomainId) {
        self.sessions[usize::from(domain.0)] += 1;
    }

    /// Removes a session from a domain, and one of its objects if that was the last session.
    ///
    /// Returns the object. Without sessions, this only removes the next object, until there are
    /// none left and the domain is free.
    pub fn release(&mut self, domain: DomainId) -> Option<AnyObject<Cmif>> {
        let sessions = &mut self.sessions[usize::from(domain.0)];
        match *sessions {
            CLOSING => {}
            1 => *sessions = CLOSING,
            _ => {
                *sessions -= 1;
                return None;
            }
        }
        let is_owned = |entry: &Entry| entry.owner == Some(domain);
        match self.entries.iter().position(is_owned) {
            Some(index) => self.free(index),
            None => {
                self.sessions[usize::from(domain.0)] = 0;
                None
            }
        }
    }

    fn free(&mut self, index: usize) -> Option<AnyObject<Cmif>> {
        let entry = &mut self.entries[index];
        entry.owner = None;
        entry.next = core::mem::replace(&mut self.free, index as u16);
        entry.object.take()
    }

    fn index(&self, domain: DomainId, id: u32) -> Option<usize> {
        let index = usize::try_from(id).ok()?.checked_sub(1)?;
        (self.entries.get(index)?.owner == Some(domain)).then_some(index)
    }

    #[doc(alias = "GetObject")]
    pub fn get(&self, domain: DomainId, id: u32) -> Option<AnyObject<Cmif>> {
        self.entries[self.index(domain, id)?].object.clone()
    }

    #[doc(alias = "UnregisterObject")]
    pub fn remove(&mut self, domain: DomainId, id: u32) -> Option<AnyObject<Cmif>> {
        self.free(self.index(domain, id)?)
    }

    /// Takes the entry for `id`, or the first one if it is zero, out of the free list.
    fn reserve(&mut self, id: u32) -> Option<usize> {
        let index = match id {
            0 => self.free,
            id => u16::try_from(id - 1).ok()?,
        };
        let entry = self.entries.get(usize::from(index))?;
        if entry.owner.is_some() {
            return None;
        }
        let next = entry.next;
        if self.free == index {
            self.free = next;
        } else {
            let previous = self
                .entries
                .iter_mut()
                .find(|entry| entry.owner.is_none() && entry.next == index)?;
            previous.next = next;
        }
        Some(usize::from(index))
    }

    /// Gives every object an ID. IDs that are not zero are fixed.
    ///
    /// An object that is not there keeps the ID zero. An error can leave some of the objects in the
    /// domain, so its session has to close.
    #[doc(alias = "ReserveIds")]
    #[doc(alias = "ReserveSpecificIds")]
    #[doc(alias = "RegisterObject")]
    pub fn insert(
        &mut self,
        domain: DomainId,
        objects: &mut [Option<AnyObject<Cmif>>],
        ids: &mut [u32],
    ) -> Result {
        let wanted = objects.iter().filter(|object| object.is_some()).count();
        let free = self.entries.iter().filter(|entry| entry.owner.is_none());
        if free.count() < wanted {
            return Err(sf::cmif::OUT_OF_DOMAIN_ENTRIES);
        }
        // Fixed IDs come first, so that no other object gets them.
        for is_fixed in [true, false] {
            for (object, id) in objects.iter_mut().zip(ids.iter_mut()) {
                if object.is_none() || (*id != 0) != is_fixed {
                    continue;
                }
                let index = self.reserve(*id).ok_or(sf::cmif::OUT_OF_DOMAIN_ENTRIES)?;
                self.entries[index].owner = Some(domain);
                self.entries[index].object = object.take();
                *id = index as u32 + 1;
            }
        }
        Ok(())
    }
}
