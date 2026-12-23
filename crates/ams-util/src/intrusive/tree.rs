// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::Cell;
use core::cmp::Ordering;
use core::fmt;
use core::marker::PhantomData;
use core::ptr::NonNull;

type Ptr<T> = Option<NonNull<T>>;
type Items<'a, T, Tag> = PhantomData<(&'a T, fn() -> Tag)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Color {
    Red,
    Black,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

impl Side {
    const fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// The field that links an item into a [`Tree`].
#[doc(alias = "IntrusiveRedBlackTreeNode")]
pub struct TreeLink<T> {
    parent: Cell<Ptr<T>>,
    left: Cell<Ptr<T>>,
    right: Cell<Ptr<T>>,
    color: Cell<Color>,
    linked: Cell<bool>,
}

impl<T> TreeLink<T> {
    pub const fn new() -> Self {
        Self {
            parent: Cell::new(None),
            left: Cell::new(None),
            right: Cell::new(None),
            color: Cell::new(Color::Black),
            linked: Cell::new(false),
        }
    }

    pub fn is_linked(&self) -> bool {
        self.linked.get()
    }

    fn child(&self, side: Side) -> &Cell<Ptr<T>> {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }
}

impl<T> Default for TreeLink<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> fmt::Debug for TreeLink<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeLink")
            .field("linked", &self.is_linked())
            .finish_non_exhaustive()
    }
}

/// An item with a [`TreeLink`] for the trees tagged with `Tag`.
///
/// # Safety
///
/// `tree_link` must return the same field of the item on every call.
pub unsafe trait TreeLinked<Tag>: Sized {
    fn tree_link(&self) -> &TreeLink<Self>;
}

/// The order of the items in the trees tagged with `Tag`.
///
/// The order of an item must not change while it is in a tree. If it does,
/// lookups can miss items.
pub trait TreeOrd<Tag>: TreeLinked<Tag> {
    fn tree_cmp(&self, other: &Self) -> Ordering;
}

/// A red-black tree of borrowed items.
#[doc(alias = "IntrusiveRedBlackTree")]
pub struct Tree<'a, T: TreeLinked<Tag>, Tag> {
    // Every item reachable from here was lent for `'a`, and only this tree
    // changes its link until it is removed.
    root: Ptr<T>,
    items: Items<'a, T, Tag>,
}

impl<'a, T: TreeOrd<Tag>, Tag> Tree<'a, T, Tag> {
    /// Adds an item, unless an equal one exists. Returns the existing one then.
    ///
    /// # Panics
    ///
    /// This and [`Tree::insert_multi`] panic if the link of the item is already
    /// in use.
    pub fn insert(&mut self, item: &'a T) -> Result<(), &'a T> {
        self.insert_impl(item, false)
    }

    /// Adds an item behind all items that are equal to it.
    pub fn insert_multi(&mut self, item: &'a T) {
        // Equal items never stop this insertion.
        let _ = self.insert_impl(item, true);
    }

    fn insert_impl(&mut self, new: &'a T, multi: bool) -> Result<(), &'a T> {
        assert!(!new.tree_link().is_linked(), "item is already in a tree");
        let mut parent = None;
        let mut side = Side::Left;
        let mut next = self.root;
        while let Some(node) = next {
            side = match new.tree_cmp(item(node)) {
                Ordering::Less => Side::Left,
                Ordering::Equal if !multi => return Err(item(node)),
                Ordering::Equal | Ordering::Greater => Side::Right,
            };
            parent = Some(node);
            next = self.link(node).child(side).get();
        }

        let link = new.tree_link();
        link.parent.set(parent);
        link.left.set(None);
        link.right.set(None);
        link.color.set(Color::Red);
        link.linked.set(true);

        let new = NonNull::from(new);
        match parent {
            Some(parent) => self.link(parent).child(side).set(Some(new)),
            None => self.root = Some(new),
        }
        self.fix_insert(new);
        Ok(())
    }

    /// Returns the item that is equal to `key`.
    #[doc(alias = "find_existing")]
    pub fn find(&self, key: &T) -> Option<&'a T> {
        self.find_by(|item| item.tree_cmp(key))
    }

    /// Returns the first item that is not less than `key`.
    #[doc(alias = "nfind")]
    pub fn lower_bound(&self, key: &T) -> Option<&'a T> {
        self.lower_bound_by(|item| item.tree_cmp(key))
    }
}

impl<'a, T: TreeLinked<Tag>, Tag> Tree<'a, T, Tag> {
    pub const fn new() -> Self {
        Self {
            root: None,
            items: PhantomData,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    #[doc(alias = "front")]
    pub fn first(&self) -> Option<&'a T> {
        self.root.map(|root| item(self.outermost(root, Side::Left)))
    }

    #[doc(alias = "back")]
    pub fn last(&self) -> Option<&'a T> {
        self.root
            .map(|root| item(self.outermost(root, Side::Right)))
    }

    /// Returns an item for which `compare` returns `Equal`.
    ///
    /// `compare` tells how an item compares to the searched position, so it
    /// must return `Less` for the first items, then `Equal`, then `Greater`.
    #[doc(alias = "find_key")]
    #[doc(alias = "find_existing_key")]
    pub fn find_by(&self, mut compare: impl FnMut(&'a T) -> Ordering) -> Option<&'a T> {
        let mut next = self.root;
        while let Some(node) = next {
            let side = match compare(item(node)) {
                Ordering::Less => Side::Right,
                Ordering::Equal => return Some(item(node)),
                Ordering::Greater => Side::Left,
            };
            next = self.link(node).child(side).get();
        }
        None
    }

    /// Returns the first item for which `compare` does not return `Less`.
    #[doc(alias = "nfind_key")]
    pub fn lower_bound_by(&self, mut compare: impl FnMut(&'a T) -> Ordering) -> Option<&'a T> {
        let mut found = None;
        let mut next = self.root;
        while let Some(node) = next {
            let side = if compare(item(node)).is_lt() {
                Side::Right
            } else {
                found = Some(item(node));
                Side::Left
            };
            next = self.link(node).child(side).get();
        }
        found
    }

    /// Removes and returns an item for which `compare` returns `Equal`.
    pub fn remove_by(&mut self, compare: impl FnMut(&'a T) -> Ordering) -> Option<&'a T> {
        self.find_by(compare).inspect(|item| self.unlink(item))
    }

    pub fn pop_first(&mut self) -> Option<&'a T> {
        self.first().inspect(|item| self.unlink(item))
    }

    /// Removes an item without a lookup.
    ///
    /// # Safety
    ///
    /// `item` must be in this tree.
    #[doc(alias = "erase")]
    #[doc(alias = "iterator_to")]
    pub unsafe fn remove(&mut self, item: &T) {
        self.unlink(item);
    }

    /// Unlinks every item.
    pub fn clear(&mut self) {
        let mut next = self.root.take();
        while let Some(node) = next {
            let link = self.link(node);
            // Taking the children makes the way back up skip them.
            next = link.left.take().or_else(|| link.right.take());
            if next.is_none() {
                link.linked.set(false);
                next = link.parent.take();
            }
        }
    }

    /// Returns the items in order.
    pub fn iter(&self) -> TreeIter<'_, 'a, T, Tag> {
        TreeIter {
            tree: self,
            front: self.root.map(|root| self.outermost(root, Side::Left)),
            back: self.root.map(|root| self.outermost(root, Side::Right)),
        }
    }

    /// Returns the items from `item` on.
    ///
    /// # Safety
    ///
    /// `item` must be in this tree.
    pub unsafe fn iter_from(&self, item: &'a T) -> TreeIter<'_, 'a, T, Tag> {
        TreeIter {
            front: Some(NonNull::from(item)),
            ..self.iter()
        }
    }

    fn link(&self, node: NonNull<T>) -> &'a TreeLink<T>
    where
        T: 'a,
    {
        item::<T>(node).tree_link()
    }

    fn outermost(&self, mut node: NonNull<T>, side: Side) -> NonNull<T> {
        while let Some(child) = self.link(node).child(side).get() {
            node = child;
        }
        node
    }

    /// Returns the next item towards `side`.
    fn neighbor(&self, mut node: NonNull<T>, side: Side) -> Ptr<T> {
        if let Some(child) = self.link(node).child(side).get() {
            return Some(self.outermost(child, side.other()));
        }
        while let Some(parent) = self.link(node).parent.get() {
            if self.side(parent, node) != side {
                return Some(parent);
            }
            node = parent;
        }
        None
    }

    fn side(&self, parent: NonNull<T>, child: NonNull<T>) -> Side {
        if self.link(parent).left.get() == Some(child) {
            Side::Left
        } else {
            Side::Right
        }
    }

    fn is_red(&self, node: Ptr<T>) -> bool {
        node.is_some_and(|node| self.link(node).color.get() == Color::Red)
    }

    /// Puts `new` in the place that `old` has below its parent.
    fn replace(&mut self, old: NonNull<T>, new: Ptr<T>) {
        let parent = self.link(old).parent.get();
        match parent {
            Some(parent) => self.link(parent).child(self.side(parent, old)).set(new),
            None => self.root = new,
        }
        if let Some(new) = new {
            self.link(new).parent.set(parent);
        }
    }

    /// Moves `node` down to `side` and its child on the other side up.
    fn rotate(&mut self, node: NonNull<T>, side: Side) {
        let Some(child) = self.link(node).child(side.other()).get() else {
            unreachable!("rotation needs a child");
        };
        let inner = self.link(child).child(side).get();
        self.link(node).child(side.other()).set(inner);
        if let Some(inner) = inner {
            self.link(inner).parent.set(Some(node));
        }
        self.replace(node, Some(child));
        self.link(child).child(side).set(Some(node));
        self.link(node).parent.set(Some(child));
    }

    fn fix_insert(&mut self, mut node: NonNull<T>) {
        while let Some(mut parent) = self.link(node).parent.get()
            && self.is_red(Some(parent))
            && let Some(grandparent) = self.link(parent).parent.get()
        {
            let side = self.side(grandparent, parent);
            let uncle = self.link(grandparent).child(side.other()).get();
            if let Some(uncle) = uncle.filter(|&uncle| self.is_red(Some(uncle))) {
                self.link(uncle).color.set(Color::Black);
                self.link(parent).color.set(Color::Black);
                self.link(grandparent).color.set(Color::Red);
                node = grandparent;
                continue;
            }
            if self.side(parent, node) != side {
                self.rotate(parent, side);
                core::mem::swap(&mut node, &mut parent);
            }
            self.link(parent).color.set(Color::Black);
            self.link(grandparent).color.set(Color::Red);
            self.rotate(grandparent, side.other());
        }
        if let Some(root) = self.root {
            self.link(root).color.set(Color::Black);
        }
    }

    fn unlink(&mut self, old: &T) {
        let link = old.tree_link();
        let node = NonNull::from(old);

        // `child` takes the place of the item that leaves its position, which
        // is the successor if the item has two children.
        let (child, parent, removed) = match (link.left.get(), link.right.get()) {
            (Some(left), Some(right)) => {
                let next = self.outermost(right, Side::Left);
                let next_link = self.link(next);
                let child = next_link.right.get();
                let removed = next_link.color.get();
                let parent = if next == right {
                    next
                } else {
                    let parent = next_link.parent.get();
                    self.replace(next, child);
                    next_link.right.set(Some(right));
                    self.link(right).parent.set(Some(next));
                    parent.unwrap_or(next)
                };
                self.replace(node, Some(next));
                next_link.left.set(Some(left));
                self.link(left).parent.set(Some(next));
                next_link.color.set(link.color.get());
                (child, Some(parent), removed)
            }
            (left, right) => {
                let child = left.or(right);
                self.replace(node, child);
                (child, link.parent.get(), link.color.get())
            }
        };

        link.parent.set(None);
        link.left.set(None);
        link.right.set(None);
        link.linked.set(false);

        if removed == Color::Black {
            self.fix_remove(child, parent);
        }
    }

    /// Restores the black height below `parent` on the side of `node`.
    fn fix_remove(&mut self, mut node: Ptr<T>, mut parent: Ptr<T>) {
        while let Some(above) = parent
            && !self.is_red(node)
        {
            // `node` can be `None`, so compare against the left child.
            let side = if self.link(above).left.get() == node {
                Side::Left
            } else {
                Side::Right
            };
            let sibling = |tree: &Self| tree.link(above).child(side.other()).get();

            if let Some(red) = sibling(self).filter(|&s| self.is_red(Some(s))) {
                self.link(red).color.set(Color::Black);
                self.link(above).color.set(Color::Red);
                self.rotate(above, side);
            }
            // The missing black item on this side implies a sibling.
            let Some(mut other) = sibling(self) else {
                unreachable!("unbalanced tree");
            };
            let near = self.link(other).child(side).get();
            let far = self.link(other).child(side.other()).get();
            if !self.is_red(near) && !self.is_red(far) {
                self.link(other).color.set(Color::Red);
                node = Some(above);
                parent = self.link(above).parent.get();
                continue;
            }
            if let Some(near) = near.filter(|_| !self.is_red(far)) {
                self.link(near).color.set(Color::Black);
                self.link(other).color.set(Color::Red);
                self.rotate(other, side.other());
                other = near;
            }
            self.link(other).color.set(self.link(above).color.get());
            self.link(above).color.set(Color::Black);
            if let Some(far) = self.link(other).child(side.other()).get() {
                self.link(far).color.set(Color::Black);
            }
            self.rotate(above, side);
            return;
        }
        if let Some(node) = node {
            self.link(node).color.set(Color::Black);
        }
    }

    /// Checks the order of parents and the balance. Returns the black height.
    #[cfg(test)]
    fn check(&self, node: Ptr<T>, parent: Ptr<T>) -> usize {
        let Some(node) = node else { return 0 };
        let link = self.link(node);
        assert!(link.is_linked());
        assert!(link.parent.get() == parent);
        assert!(!self.is_red(Some(node)) || !self.is_red(parent));
        let left = self.check(link.left.get(), Some(node));
        let right = self.check(link.right.get(), Some(node));
        assert_eq!(left, right);
        left + usize::from(!self.is_red(Some(node)))
    }
}

/// Returns the item behind a pointer from a tree or one of its links.
fn item<'a, T>(ptr: NonNull<T>) -> &'a T {
    // SAFETY: Trees only store pointers to items that are borrowed for longer
    // than the tree lives, and unlink an item before they let go of it.
    unsafe { ptr.as_ref() }
}

impl<T: TreeLinked<Tag>, Tag> Drop for Tree<'_, T, Tag> {
    fn drop(&mut self) {
        self.clear();
    }
}

impl<T: TreeLinked<Tag>, Tag> Default for Tree<'_, T, Tag> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: TreeLinked<Tag> + fmt::Debug, Tag> fmt::Debug for Tree<'_, T, Tag> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self).finish()
    }
}

impl<'s, 'a, T: TreeLinked<Tag>, Tag> IntoIterator for &'s Tree<'a, T, Tag> {
    type Item = &'a T;
    type IntoIter = TreeIter<'s, 'a, T, Tag>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The iterator of [`Tree::iter`].
pub struct TreeIter<'s, 'a, T: TreeLinked<Tag>, Tag> {
    tree: &'s Tree<'a, T, Tag>,
    front: Ptr<T>,
    back: Ptr<T>,
}

impl<'a, T: TreeLinked<Tag>, Tag> Iterator for TreeIter<'_, 'a, T, Tag> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        let current = self.front?;
        if self.front == self.back {
            (self.front, self.back) = (None, None);
        } else {
            self.front = self.tree.neighbor(current, Side::Right);
        }
        Some(item(current))
    }
}

impl<'a, T: TreeLinked<Tag>, Tag> DoubleEndedIterator for TreeIter<'_, 'a, T, Tag> {
    fn next_back(&mut self) -> Option<&'a T> {
        let current = self.back?;
        if self.front == self.back {
            (self.front, self.back) = (None, None);
        } else {
            self.back = self.tree.neighbor(current, Side::Left);
        }
        Some(item(current))
    }
}

impl<T: TreeLinked<Tag>, Tag> fmt::Debug for TreeIter<'_, '_, T, Tag> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeIter").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::collections::BTreeSet;
    use std::vec::Vec;

    use super::*;
    use crate::TinyMt;

    struct Node {
        key: u32,
        link: TreeLink<Node>,
    }

    crate::impl_linked!(TreeLinked<()> for Node { link });

    impl TreeOrd<()> for Node {
        fn tree_cmp(&self, other: &Self) -> Ordering {
            self.key.cmp(&other.key)
        }
    }

    fn node(key: u32) -> Node {
        Node {
            key,
            link: TreeLink::new(),
        }
    }

    #[test]
    fn stays_balanced_and_matches_a_btree() {
        let nodes: Vec<_> = (0..200).map(node).collect();
        let mut rng = TinyMt::from_seed(1);
        let mut tree = Tree::<Node, ()>::new();
        let mut expected = BTreeSet::new();

        for _ in 0..4000 {
            let key = rng.next_u32() % 200;
            let node = &nodes[key as usize];
            if expected.insert(key) {
                assert!(tree.insert(node).is_ok());
            } else {
                expected.remove(&key);
                let removed = tree.remove_by(|item| item.key.cmp(&key)).unwrap();
                assert!(core::ptr::eq(removed, node));
                assert!(!node.link.is_linked());
            }
            tree.check(tree.root, None);

            let bound = rng.next_u32() % 210;
            assert_eq!(
                tree.lower_bound_by(|item| item.key.cmp(&bound))
                    .map(|n| n.key),
                expected.range(bound..).next().copied()
            );
            assert_eq!(tree.first().map(|n| n.key), expected.first().copied());
            assert_eq!(tree.last().map(|n| n.key), expected.last().copied());
        }
        assert!(tree.iter().map(|n| n.key).eq(expected.iter().copied()));
        assert!(
            tree.iter()
                .rev()
                .map(|n| n.key)
                .eq(expected.iter().rev().copied())
        );

        drop(tree);
        assert!(nodes.iter().all(|node| !node.link.is_linked()));
    }

    #[test]
    fn rejects_equal_items_or_keeps_them_in_order() {
        let (a, b, c) = (node(5), node(5), node(5));
        let mut tree = Tree::<Node, ()>::new();
        assert!(tree.insert(&a).is_ok());
        assert!(
            tree.insert(&b)
                .is_err_and(|existing| core::ptr::eq(existing, &a))
        );
        tree.insert_multi(&b);
        tree.insert_multi(&c);
        let order: Vec<_> = tree.iter().map(core::ptr::from_ref).collect();
        assert_eq!(order, [&raw const a, &raw const b, &raw const c]);

        // SAFETY: `b` is in the tree.
        unsafe { tree.remove(&b) };
        assert_eq!(tree.iter().count(), 2);
        // SAFETY: `c` is in the tree.
        assert_eq!(unsafe { tree.iter_from(&c) }.count(), 1);
    }

    #[test]
    #[should_panic = "already in a tree"]
    fn refuses_a_linked_item() {
        let a = node(1);
        let mut first = Tree::<Node, ()>::new();
        let mut second = Tree::<Node, ()>::new();
        first.insert_multi(&a);
        second.insert_multi(&a);
    }
}
