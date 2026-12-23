// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The objects that the computer knows: their ids and paths. The records and both search trees
//! live inside the [`Heap`], so its limit covers them.

use alloc::rc::Rc;
use core::cell::Cell;
use core::cmp::Ordering;

use crate::heap::{Heap, HeapUsage};
use crate::{Error, Result};

const NIL: u32 = u32::MAX;

// Offsets in a record.
const NAME_LINKS: u32 = 0;
const ID_LINKS: u32 = 8;
const PARENT_ID: u32 = 16;
const OBJECT_ID: u32 = 20;
const PATH_LENGTH: u32 = 24;
const PATH: u32 = 28;

/// The size that upstream charges for a record without its path. It decides how many objects
/// fit.
const RECORD_SIZE: usize = 56;

const fn record_size(path_length: usize) -> usize {
    RECORD_SIZE + path_length + 1
}

/// A record in the heap. It is valid until the session ends or the object is deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Object(u32);

#[derive(Clone, Copy)]
enum Index {
    Name,
    Id,
}

/// Which child of a node.
const LEFT: u32 = 0;
const RIGHT: u32 = 4;

/// All file systems of the SD card ignore the case of ASCII letters.
fn compare_names(left: &[u8], right: &[u8]) -> Ordering {
    let lower = u8::to_ascii_lowercase;
    left.iter().map(lower).cmp(right.iter().map(lower))
}

/// A fixed random number for each position, which keeps the trees balanced.
fn priority(node: u32) -> u32 {
    let mixed = (node ^ (node >> 16)).wrapping_mul(0x7FEB_352D);
    let mixed = (mixed ^ (mixed >> 15)).wrapping_mul(0x846C_A68B);
    mixed ^ (mixed >> 16)
}

pub(crate) struct Database {
    heap: Heap,
    roots: [u32; 2],
    next_object_id: u32,
}

impl Default for Database {
    fn default() -> Self {
        Self {
            heap: Heap::default(),
            roots: [NIL; 2],
            next_object_id: 0,
        }
    }
}

impl Database {
    pub fn usage(&self) -> Rc<Cell<HeapUsage>> {
        self.heap.usage()
    }

    pub fn initialize(&mut self, block_size: usize) {
        self.heap.initialize(block_size);
        self.roots = [NIL; 2];
        self.next_object_id = 1;
    }

    pub fn finalize(&mut self) {
        self.heap.finalize();
        self.roots = [NIL; 2];
        self.next_object_id = 0;
    }

    pub fn path(&self, object: Object) -> &[u8] {
        let length = self.heap.u32(object.0 + PATH_LENGTH) as usize;
        self.heap.bytes(object.0 + PATH, length)
    }

    pub fn parent_id(&self, object: Object) -> u32 {
        self.heap.u32(object.0 + PARENT_ID)
    }

    /// Zero while the object is not registered.
    pub fn id(&self, object: Object) -> u32 {
        self.heap.u32(object.0 + OBJECT_ID)
    }

    /// Makes a record that no search finds yet.
    pub fn allocate(&mut self, parent_path: &[u8], name: &[u8], parent_id: u32) -> Result<Object> {
        let length = parent_path.len() + 1 + name.len();
        let position = self.heap.allocate(record_size(length));
        let object = Object(position.ok_or(Error::OutOfMemory)?);
        self.heap.set_u32(object.0 + PARENT_ID, parent_id);
        self.heap.set_u32(object.0 + OBJECT_ID, 0);
        self.heap.set_u32(object.0 + PATH_LENGTH, length as u32);
        let path = self.heap.bytes_mut(object.0 + PATH, length);
        let (parent, rest) = path.split_at_mut(parent_path.len());
        parent.copy_from_slice(parent_path);
        rest[0] = b'/';
        rest[1..].copy_from_slice(name);
        Ok(object)
    }

    /// Returns the object with this path, and makes one if there is none. The flag says whether
    /// it is new.
    pub fn create_or_find(
        &mut self,
        parent_path: &[u8],
        name: &[u8],
        parent_id: u32,
    ) -> Result<(Object, bool)> {
        let object = self.allocate(parent_path, name, parent_id)?;
        match self.find(self.path(object)) {
            Some(existing) => {
                self.delete(object);
                Ok((existing, false))
            }
            None => Ok((object, true)),
        }
    }

    /// Gives the object an id, unless it has one. Without a wish, the next free one.
    pub fn register(&mut self, object: Object, desired_id: Option<u32>) -> u32 {
        if self.id(object) != 0 {
            return self.id(object);
        }
        let id = desired_id.unwrap_or_else(|| {
            let id = self.next_object_id;
            self.next_object_id = id.wrapping_add(1);
            id
        });
        self.heap.set_u32(object.0 + OBJECT_ID, id);
        for index in [Index::Id, Index::Name] {
            let root = self.roots[index as usize];
            self.roots[index as usize] = self.insert(index, root, object.0);
        }
        id
    }

    pub fn delete(&mut self, object: Object) {
        if self.id(object) != 0 {
            for index in [Index::Id, Index::Name] {
                let root = self.roots[index as usize];
                self.roots[index as usize] = self.remove(index, root, object.0);
            }
            self.heap.set_u32(object.0 + OBJECT_ID, 0);
        }
        let size = record_size(self.path(object).len());
        self.heap.deallocate(object.0, size);
    }

    pub fn create_and_register(
        &mut self,
        parent_path: &[u8],
        name: &[u8],
        parent_id: u32,
    ) -> Result<u32> {
        let (object, _) = self.create_or_find(parent_path, name, parent_id)?;
        Ok(self.register(object, None))
    }

    pub fn get(&self, object_id: u32) -> Option<Object> {
        let mut node = self.roots[Index::Id as usize];
        while node != NIL {
            let side = match object_id.cmp(&self.id(Object(node))) {
                Ordering::Less => LEFT,
                Ordering::Greater => RIGHT,
                Ordering::Equal => return Some(Object(node)),
            };
            node = self.child(Index::Id, node, side);
        }
        None
    }

    pub fn find(&self, path: &[u8]) -> Option<Object> {
        let mut node = self.roots[Index::Name as usize];
        while node != NIL {
            let side = match compare_names(path, self.path(Object(node))) {
                Ordering::Less => LEFT,
                Ordering::Greater => RIGHT,
                Ordering::Equal => return Some(Object(node)),
            };
            node = self.child(Index::Name, node, side);
        }
        None
    }

    fn link(index: Index, node: u32, side: u32) -> u32 {
        let links = match index {
            Index::Name => NAME_LINKS,
            Index::Id => ID_LINKS,
        };
        node + links + side
    }

    fn child(&self, index: Index, node: u32, side: u32) -> u32 {
        self.heap.u32(Self::link(index, node, side))
    }

    fn set_child(&mut self, index: Index, node: u32, side: u32, child: u32) {
        self.heap.set_u32(Self::link(index, node, side), child);
    }

    fn compare(&self, index: Index, left: u32, right: u32) -> Ordering {
        let (left, right) = (Object(left), Object(right));
        match index {
            Index::Name => compare_names(self.path(left), self.path(right)),
            Index::Id => self.id(left).cmp(&self.id(right)),
        }
    }

    /// Splits a tree into the nodes before and after the key.
    fn split(&mut self, index: Index, root: u32, key: u32) -> (u32, u32) {
        if root == NIL {
            return (NIL, NIL);
        }
        if self.compare(index, root, key) == Ordering::Less {
            let (before, after) = self.split(index, self.child(index, root, RIGHT), key);
            self.set_child(index, root, RIGHT, before);
            (root, after)
        } else {
            let (before, after) = self.split(index, self.child(index, root, LEFT), key);
            self.set_child(index, root, LEFT, after);
            (before, root)
        }
    }

    /// Joins two trees. All of `before` is ordered before all of `after`.
    fn join(&mut self, index: Index, before: u32, after: u32) -> u32 {
        if before == NIL {
            return after;
        }
        if after == NIL {
            return before;
        }
        if priority(before) > priority(after) {
            let joined = self.join(index, self.child(index, before, RIGHT), after);
            self.set_child(index, before, RIGHT, joined);
            before
        } else {
            let joined = self.join(index, before, self.child(index, after, LEFT));
            self.set_child(index, after, LEFT, joined);
            after
        }
    }

    fn insert(&mut self, index: Index, root: u32, node: u32) -> u32 {
        if root == NIL || priority(node) > priority(root) {
            let (before, after) = self.split(index, root, node);
            self.set_child(index, node, LEFT, before);
            self.set_child(index, node, RIGHT, after);
            return node;
        }
        let side = if self.compare(index, node, root) == Ordering::Less {
            LEFT
        } else {
            RIGHT
        };
        let child = self.insert(index, self.child(index, root, side), node);
        self.set_child(index, root, side, child);
        root
    }

    fn remove(&mut self, index: Index, root: u32, node: u32) -> u32 {
        if root == NIL {
            return NIL;
        }
        if root == node {
            let before = self.child(index, root, LEFT);
            let after = self.child(index, root, RIGHT);
            return self.join(index, before, after);
        }
        let side = if self.compare(index, node, root) == Ordering::Less {
            LEFT
        } else {
            RIGHT
        };
        let child = self.remove(index, self.child(index, root, side), node);
        self.set_child(index, root, side, child);
        root
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::vec::Vec;

    use super::*;

    fn database(block_size: usize) -> Database {
        let mut database = Database::default();
        database.initialize(block_size);
        database
    }

    #[test]
    fn finds_objects_by_path_and_id_after_many_changes() {
        let mut database = database(1 << 20);
        let names: Vec<_> = (0..2000u32)
            .map(|i| format!("file {}", i.wrapping_mul(977) % 2000))
            .collect();
        let ids: Vec<_> = names
            .iter()
            .map(|name| {
                database
                    .create_and_register(b"/", name.as_bytes(), 7)
                    .unwrap()
            })
            .collect();
        for &id in ids.iter().step_by(3) {
            let object = database.get(id).unwrap();
            database.delete(object);
        }
        for (index, (name, &id)) in names.iter().zip(&ids).enumerate() {
            let path = format!("//{}", name.to_uppercase());
            let found = database.find(path.as_bytes());
            assert_eq!(found, database.get(id));
            assert_eq!(found.is_some(), index % 3 != 0);
        }
    }

    #[test]
    fn charges_what_upstream_charges_and_takes_back_only_the_last() {
        let mut database = database(1024);
        let usage = database.usage();
        assert_eq!(usage.get().total, 2048);
        let (first, _) = database.create_or_find(b"", b"", 0).unwrap();
        assert_eq!(usage.get().used, 64);
        database.register(first, Some(5));
        let (second, is_new) = database.create_or_find(b"/", b"abcdef", 5).unwrap();
        assert!(is_new);
        assert_eq!(usage.get().used, 64 + 72);
        database.register(second, None);
        assert_eq!(
            database.create_or_find(b"/", b"ABCDEF", 5),
            Ok((second, false))
        );
        assert_eq!(usage.get().used, 64 + 72);
        database.delete(first);
        assert_eq!(usage.get().used, 64 + 72);
        database.delete(second);
        assert_eq!(usage.get().used, 64);
    }

    #[test]
    fn goes_on_in_the_second_block_and_then_is_full() {
        let mut database = database(160);
        let usage = database.usage();
        for name in [b"a", b"b", b"c", b"d"] {
            database.create_and_register(b"", name, 1).unwrap();
        }
        assert_eq!(usage.get().used, 160 + 128);
        assert_eq!(
            database.create_and_register(b"", b"e", 1),
            Err(Error::OutOfMemory)
        );
        assert_eq!(
            database.create_and_register(b"", &[b'x'; 200], 1),
            Err(Error::OutOfMemory)
        );
        database.finalize();
        assert_eq!(usage.get(), HeapUsage::default());
    }
}
