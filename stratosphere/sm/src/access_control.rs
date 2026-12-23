// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Lists of the services that a program may use or offer.
//!
//! An entry has a byte with the size of the name minus one and a flag for services that the program
//! offers, and then the name. A name that ends with `*` stands for all with the same start.

use ams_results::{Result, sm};
use ams_sf::InBuffer;
use ams_sm::ServiceName;

const HOST: u8 = 1 << 7;
const SIZE_MASK: u8 = 7;
const WILDCARD: u8 = b'*';

/// Whether a program connects to a service or offers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Client,
    Host,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    access: Access,
    name: ServiceName,
    /// The number of bytes before the wildcard, if there is one.
    prefix: Option<usize>,
}

impl Entry {
    fn allows(&self, wanted: &Self) -> bool {
        self.access == wanted.access
            && match (self.prefix, wanted.prefix) {
                (Some(prefix), None) => self.name.0[..prefix] == wanted.name.0[..prefix],
                // The original never compares these names. Programs may depend on it.
                (None, Some(_)) => true,
                _ => self.name == wanted.name,
            }
    }
}

/// Bytes that can be in the memory of a client.
pub trait Source: Copy {
    fn size(self) -> usize;

    /// Fills `target` with the bytes at `offset`, which must exist.
    fn read(self, offset: usize, target: &mut [u8]);
}

impl Source for &[u8] {
    fn size(self) -> usize {
        self.len()
    }

    fn read(self, offset: usize, target: &mut [u8]) {
        target.copy_from_slice(&self[offset..][..target.len()]);
    }
}

impl Source for InBuffer<'_> {
    fn size(self) -> usize {
        self.len()
    }

    fn read(self, offset: usize, target: &mut [u8]) {
        self.skip(offset).copy_to(target);
    }
}

/// Returns the entries up to the first one that is cut off.
#[doc(alias = "AccessControlEntry")]
fn entries(source: impl Source) -> impl Iterator<Item = Entry> {
    let mut offset = 0;
    core::iter::from_fn(move || {
        let rest = source.size().checked_sub(offset + 1)?;
        let mut head = [0];
        source.read(offset, &mut head);
        let name_size = usize::from(head[0] & SIZE_MASK) + 1;
        if rest < name_size {
            return None;
        }
        let mut name = ServiceName::INVALID;
        source.read(offset + 1, &mut name.0[..name_size]);
        offset += 1 + name_size;
        Some(Entry {
            access: match head[0] & HOST {
                0 => Access::Client,
                _ => Access::Host,
            },
            name,
            prefix: (name.0[name_size - 1] == WILDCARD).then_some(name_size - 1),
        })
    })
}

fn check(list: impl Source, wanted: &Entry) -> Result {
    match entries(list).any(|entry| entry.allows(wanted)) {
        true => Ok(()),
        false => Err(sm::NOT_ALLOWED),
    }
}

/// Checks that a program with `list` may use or offer a service.
#[doc(alias = "ValidateAccessControl")]
pub fn check_service(list: &[u8], name: ServiceName, access: Access) -> Result {
    let wanted = Entry {
        access,
        name,
        prefix: None,
    };
    check(list, &wanted)
}

/// Checks that `restriction` allows everything in `list`.
#[doc(alias = "ValidateAccessControl")]
pub fn check_list(restriction: impl Source, list: &[u8]) -> Result {
    entries(list).try_for_each(|entry| check(restriction, &entry))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(entries: &[(Access, &str)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (access, name) in entries {
            let host = if *access == Access::Host { HOST } else { 0 };
            bytes.push(host | (name.len() as u8 - 1));
            bytes.extend_from_slice(name.as_bytes());
        }
        bytes
    }

    fn is_allowed(entries: &[(Access, &str)], access: Access, name: &str) -> bool {
        check_service(&list(entries), ServiceName::new(name), access).is_ok()
    }

    #[test]
    fn allows_names_and_wildcards() {
        use Access::{Client, Host};
        assert!(is_allowed(
            &[(Client, "a"), (Client, "fsp-srv")],
            Client,
            "fsp-srv"
        ));
        assert!(!is_allowed(&[(Client, "fsp-srv")], Host, "fsp-srv"));
        assert!(!is_allowed(&[(Client, "fsp-srv")], Client, "fsp-sr"));
        assert!(!is_allowed(&[(Client, "fsp-sr")], Client, "fsp-srv"));
        assert!(is_allowed(&[(Host, "fsp*")], Host, "fsp-srv"));
        assert!(is_allowed(&[(Host, "fsp*")], Host, "fsp"));
        assert!(!is_allowed(&[(Host, "fsp*")], Host, "fs"));
        assert!(is_allowed(&[(Client, "*")], Client, "anything"));
        assert!(!is_allowed(&[(Client, "*")], Host, "anything"));
        assert!(!is_allowed(&[], Client, "anything"));
    }

    #[test]
    fn restrictions_apply_to_every_entry() {
        use Access::{Client, Host};
        let check = |restriction: &[_], wanted: &[_]| {
            check_list(list(restriction).as_slice(), &list(wanted)).is_ok()
        };
        assert!(check(&[], &[]));
        assert!(check(
            &[(Client, "a"), (Host, "b*")],
            &[(Host, "bc"), (Client, "a")]
        ));
        assert!(!check(
            &[(Client, "a"), (Host, "b*")],
            &[(Host, "bc"), (Client, "b")]
        ));
        assert!(check(&[(Client, "b*")], &[(Client, "b*")]));
        assert!(!check(&[(Client, "b*")], &[(Client, "bc*")]));
        assert!(!check(&[(Client, "b*")], &[(Host, "*")]));
        assert!(check(&[(Client, "b")], &[(Client, "c*")]));
    }

    #[test]
    fn ignores_what_is_cut_off() {
        let mut bytes = list(&[(Access::Client, "first"), (Access::Client, "second")]);
        let is_allowed = |bytes: &[u8], name| {
            check_service(bytes, ServiceName::new(name), Access::Client).is_ok()
        };
        assert!(is_allowed(&bytes, "second"));
        bytes.pop();
        assert!(!is_allowed(&bytes, "second") && !is_allowed(&bytes, "secon"));
        assert!(is_allowed(&bytes, "first"));
        for size in 0..6 {
            assert_eq!(entries(&bytes[..size]).count(), 0);
        }
    }
}
