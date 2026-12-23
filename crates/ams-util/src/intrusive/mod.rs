// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Containers that link items through a field of the item, without allocating.
//!
//! An item is lent to a container as `&'a T`, so it can neither move nor go
//! away while it is linked. Everything that an item changes while it is in a
//! container needs interior mutability. Dropping a container unlinks its items.
//!
//! An item can be in several containers at once through several links. Each
//! link belongs to a tag type:
//!
//! ```
//! use ams_util::{impl_linked, intrusive::{List, ListLink}};
//!
//! struct Sleeping;
//!
//! struct Thread {
//!     id: u32,
//!     sleep_link: ListLink<Thread>,
//! }
//!
//! impl_linked!(ListLinked<Sleeping> for Thread { sleep_link });
//!
//! let threads = [1, 2, 3].map(|id| Thread { id, sleep_link: ListLink::new() });
//! let mut sleeping = List::<Thread, Sleeping>::new();
//! for thread in &threads {
//!     sleeping.push_back(thread);
//! }
//! assert_eq!(sleeping.pop_front().map(|thread| thread.id), Some(1));
//! assert_eq!(sleeping.iter().map(|thread| thread.id).sum::<u32>(), 5);
//! ```
//!
//! Links and containers are neither `Send` nor `Sync`. Code that shares them
//! wraps them in its own lock type.

#![allow(unsafe_code)]

mod list;
mod tree;

pub use list::{CursorMut, List, ListIter, ListLink, ListLinked};
pub use tree::{Tree, TreeIter, TreeLink, TreeLinked, TreeOrd};

/// Implements [`ListLinked`] or [`TreeLinked`] for a struct field.
#[macro_export]
#[doc(alias = "IntrusiveListMemberTraits")]
#[doc(alias = "IntrusiveListBaseTraits")]
#[doc(alias = "IntrusiveRedBlackTreeMemberTraits")]
#[doc(alias = "IntrusiveRedBlackTreeBaseTraits")]
macro_rules! impl_linked {
    (ListLinked<$tag:ty> for $type:ty { $field:ident }) => {
        // SAFETY: This always returns the same field of the item.
        unsafe impl $crate::intrusive::ListLinked<$tag> for $type {
            fn list_link(&self) -> &$crate::intrusive::ListLink<Self> {
                let Self { $field, .. } = self;
                $field
            }
        }
    };
    (TreeLinked<$tag:ty> for $type:ty { $field:ident }) => {
        // SAFETY: This always returns the same field of the item.
        unsafe impl $crate::intrusive::TreeLinked<$tag> for $type {
            fn tree_link(&self) -> &$crate::intrusive::TreeLink<Self> {
                let Self { $field, .. } = self;
                $field
            }
        }
    };
}
