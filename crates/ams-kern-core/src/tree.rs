// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! An ordered tree whose nodes are parts of values in an arena.
//!
//! This is a treap: it is ordered by key and is a heap by random weights, which
//! keeps it balanced in expectation. Nothing here recurses, because kernel
//! stacks are small.

use crate::arena::{Index, Link};

/// The part of a value that links it into a [`Tree`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Node {
    left: Link,
    right: Link,
    weight: u32,
}

impl Node {
    pub const UNLINKED: Self = Self {
        left: Link::NONE,
        right: Link::NONE,
        weight: 0,
    };
}

/// Access to the nodes of a tree.
///
/// Two values in one tree must not have the same key.
pub(crate) trait Nodes {
    type Key: Ord;

    fn key(&self, index: Index) -> Self::Key;
    fn node(&self, index: Index) -> &Node;
    fn node_mut(&mut self, index: Index) -> &mut Node;
}

/// A link in the tree.
#[derive(Clone, Copy)]
enum Place {
    Root,
    Left(Index),
    Right(Index),
}

#[derive(Debug)]
pub(crate) struct Tree {
    root: Link,
}

impl Tree {
    pub const fn new() -> Self {
        Self { root: Link::NONE }
    }

    pub const fn is_empty(&self) -> bool {
        self.root.get().is_none()
    }

    fn set(&mut self, nodes: &mut impl Nodes, place: Place, link: Link) {
        match place {
            Place::Root => self.root = link,
            Place::Left(parent) => nodes.node_mut(parent).left = link,
            Place::Right(parent) => nodes.node_mut(parent).right = link,
        }
    }

    /// Adds a value. `weight` must be random.
    pub fn insert(&mut self, nodes: &mut impl Nodes, new: Index, weight: u32) {
        let key = nodes.key(new);
        let mut place = Place::Root;
        let mut below = self.root;
        while let Some(index) = below.get()
            && nodes.node(index).weight >= weight
        {
            (place, below) = if nodes.key(index) < key {
                (Place::Right(index), nodes.node(index).right)
            } else {
                (Place::Left(index), nodes.node(index).left)
            };
        }
        self.set(nodes, place, new.into());

        // Split the subtree at this place into the nodes before and after.
        *nodes.node_mut(new) = Node {
            weight,
            ..Node::UNLINKED
        };
        let mut before = Place::Left(new);
        let mut after = Place::Right(new);
        while let Some(index) = below.get() {
            if nodes.key(index) < key {
                self.set(nodes, before, index.into());
                before = Place::Right(index);
                below = nodes.node(index).right;
            } else {
                self.set(nodes, after, index.into());
                after = Place::Left(index);
                below = nodes.node(index).left;
            }
        }
        self.set(nodes, before, Link::NONE);
        self.set(nodes, after, Link::NONE);
    }

    /// Removes a value.
    ///
    /// # Panics
    ///
    /// Panics if the value is not in the tree.
    pub fn remove(&mut self, nodes: &mut impl Nodes, old: Index) {
        let key = nodes.key(old);
        let mut place = Place::Root;
        let mut link = self.root;
        while link != old.into() {
            let index = link.get().expect("value is not in the tree");
            (place, link) = if nodes.key(index) < key {
                (Place::Right(index), nodes.node(index).right)
            } else {
                (Place::Left(index), nodes.node(index).left)
            };
        }

        // Merge both children into the place of the old node.
        let Node {
            mut left,
            mut right,
            ..
        } = core::mem::replace(nodes.node_mut(old), Node::UNLINKED);
        while let (Some(l), Some(r)) = (left.get(), right.get()) {
            if nodes.node(l).weight >= nodes.node(r).weight {
                self.set(nodes, place, l.into());
                place = Place::Right(l);
                left = nodes.node(l).right;
            } else {
                self.set(nodes, place, r.into());
                place = Place::Left(r);
                right = nodes.node(r).left;
            }
        }
        self.set(nodes, place, left.get().or(right.get()).into());
    }

    /// Returns the value with the lowest key.
    pub fn first(&self, nodes: &impl Nodes) -> Option<Index> {
        let mut first = self.root.get()?;
        while let Some(left) = nodes.node(first).left.get() {
            first = left;
        }
        Some(first)
    }

    /// Returns the value with the lowest key that `is_before` rejects.
    ///
    /// `is_before` must accept a key if it accepts a higher one.
    pub fn lower_bound<N: Nodes>(
        &self,
        nodes: &N,
        is_before: impl Fn(&N::Key) -> bool,
    ) -> Option<Index> {
        let mut found = None;
        let mut link = self.root;
        while let Some(index) = link.get() {
            if is_before(&nodes.key(index)) {
                link = nodes.node(index).right;
            } else {
                found = Some(index);
                link = nodes.node(index).left;
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use ams_util::TinyMt;

    use super::*;
    use crate::arena::{Arena, leak_slots};

    struct Value {
        key: u32,
        node: Node,
    }

    impl Nodes for Arena<Value> {
        type Key = u32;

        fn key(&self, index: Index) -> u32 {
            self.at(index).key
        }

        fn node(&self, index: Index) -> &Node {
            &self.at(index).node
        }

        fn node_mut(&mut self, index: Index) -> &mut Node {
            &mut self.at_mut(index).node
        }
    }

    fn depth(nodes: &Arena<Value>, link: Link) -> usize {
        link.get().map_or(0, |index| {
            let Node {
                left,
                right,
                weight,
            } = *nodes.node(index);
            for child in [left, right].into_iter().filter_map(Link::get) {
                assert!(nodes.node(child).weight <= weight);
            }
            1 + depth(nodes, left).max(depth(nodes, right))
        })
    }

    fn keys(tree: &Tree, nodes: &Arena<Value>) -> Vec<u32> {
        let next = |key| tree.lower_bound(nodes, |&other| other <= key);
        std::iter::successors(tree.first(nodes), |&index| next(nodes.key(index)))
            .map(|index| nodes.key(index))
            .collect()
    }

    #[test]
    fn matches_a_sorted_list() {
        let mut random = TinyMt::from_seed(7);
        let mut nodes = Arena::new(leak_slots(300));
        let mut tree = Tree::new();
        let mut expected: Vec<(u32, Index)> = Vec::new();
        for step in 0..4000 {
            let grow = if step < 2000 { 3 } else { 1 };
            if expected.len() < 300 && random.next_u32() % 4 < grow {
                let key = random.next_u32() % 10_000;
                if expected.iter().any(|&(other, _)| other == key) {
                    continue;
                }
                let node = Node::UNLINKED;
                let index = nodes.insert(Value { key, node }).unwrap();
                tree.insert(&mut nodes, index, random.next_u32());
                expected.push((key, index));
            } else if !expected.is_empty() {
                let at = random.next_u32() as usize % expected.len();
                let (_, index) = expected.swap_remove(at);
                tree.remove(&mut nodes, index);
                nodes.remove(index);
            }
            if step % 50 == 0 {
                let mut sorted: Vec<_> = expected.iter().map(|&(key, _)| key).collect();
                sorted.sort_unstable();
                assert_eq!(keys(&tree, &nodes), sorted);
                assert!(depth(&nodes, tree.root) <= 40);
            }
        }
    }

    #[test]
    fn stays_flat_for_sorted_input() {
        let mut random = TinyMt::from_seed(1);
        let mut nodes = Arena::new(leak_slots(1000));
        let mut tree = Tree::new();
        for key in 0..1000 {
            let node = Node::UNLINKED;
            let index = nodes.insert(Value { key, node }).unwrap();
            tree.insert(&mut nodes, index, random.next_u32());
        }
        assert!(depth(&nodes, tree.root) <= 40);
        assert_eq!(keys(&tree, &nodes), (0..1000).collect::<Vec<_>>());
        assert_eq!(tree.lower_bound(&nodes, |&key| key < 1000), None);
    }
}
