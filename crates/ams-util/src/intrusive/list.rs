// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::Cell;
use core::fmt;
use core::marker::PhantomData;
use core::ptr::NonNull;

type Ptr<T> = Option<NonNull<T>>;
type Items<'a, T, Tag> = PhantomData<(&'a T, fn() -> Tag)>;

/// The field that links an item into a [`List`].
#[doc(alias = "IntrusiveListNode")]
pub struct ListLink<T> {
    prev: Cell<Ptr<T>>,
    next: Cell<Ptr<T>>,
    linked: Cell<bool>,
}

impl<T> ListLink<T> {
    pub const fn new() -> Self {
        Self {
            prev: Cell::new(None),
            next: Cell::new(None),
            linked: Cell::new(false),
        }
    }

    #[doc(alias = "IsLinked")]
    pub fn is_linked(&self) -> bool {
        self.linked.get()
    }

    fn set(&self, prev: Ptr<T>, next: Ptr<T>) {
        self.prev.set(prev);
        self.next.set(next);
        self.linked.set(true);
    }

    fn reset(&self) {
        self.prev.set(None);
        self.next.set(None);
        self.linked.set(false);
    }
}

impl<T> Default for ListLink<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> fmt::Debug for ListLink<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListLink")
            .field("linked", &self.is_linked())
            .finish_non_exhaustive()
    }
}

/// An item with a [`ListLink`] for the lists tagged with `Tag`.
///
/// # Safety
///
/// `list_link` must return the same field of the item on every call.
pub unsafe trait ListLinked<Tag>: Sized {
    fn list_link(&self) -> &ListLink<Self>;
}

/// A doubly linked list of borrowed items.
#[doc(alias = "IntrusiveList")]
pub struct List<'a, T: ListLinked<Tag>, Tag> {
    // Every item reachable from here was lent for `'a`, and only this list
    // changes its link until it is removed.
    first: Ptr<T>,
    last: Ptr<T>,
    items: Items<'a, T, Tag>,
}

impl<'a, T: ListLinked<Tag>, Tag> List<'a, T, Tag> {
    pub const fn new() -> Self {
        Self {
            first: None,
            last: None,
            items: PhantomData,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.first.is_none()
    }

    /// Counts the items, which takes linear time.
    #[doc(alias = "size")]
    pub fn len(&self) -> usize {
        self.iter().count()
    }

    pub fn front(&self) -> Option<&'a T> {
        self.first.map(item)
    }

    pub fn back(&self) -> Option<&'a T> {
        self.last.map(item)
    }

    /// Adds an item at the front.
    ///
    /// # Panics
    ///
    /// This and the other methods that add an item panic if the link of the
    /// item is already in use.
    pub fn push_front(&mut self, item: &'a T) {
        self.link(None, item, self.first);
    }

    /// Adds an item at the back.
    pub fn push_back(&mut self, item: &'a T) {
        self.link(self.last, item, None);
    }

    pub fn pop_front(&mut self) -> Option<&'a T> {
        self.front().inspect(|item| self.unlink(item))
    }

    pub fn pop_back(&mut self) -> Option<&'a T> {
        self.back().inspect(|item| self.unlink(item))
    }

    /// Removes an item in constant time.
    ///
    /// # Safety
    ///
    /// `item` must be in this list.
    #[doc(alias = "erase")]
    #[doc(alias = "iterator_to")]
    pub unsafe fn remove(&mut self, item: &T) {
        self.unlink(item);
    }

    /// Unlinks every item.
    pub fn clear(&mut self) {
        while self.pop_front().is_some() {}
    }

    /// Keeps the items for which `keep` returns true.
    pub fn retain(&mut self, mut keep: impl FnMut(&'a T) -> bool) {
        let mut cursor = self.cursor_front();
        while let Some(item) = cursor.current() {
            if keep(item) {
                cursor.move_next();
            } else {
                cursor.remove_current();
            }
        }
    }

    /// Moves every item of `other` to the back of this list.
    pub fn append(&mut self, other: &mut Self) {
        self.cursor_end().splice_before(other);
    }

    pub fn iter(&self) -> ListIter<'_, 'a, T, Tag> {
        ListIter {
            front: self.first,
            back: self.last,
            list: PhantomData,
        }
    }

    /// Returns a cursor at the first item, or at the end if there is none.
    pub fn cursor_front(&mut self) -> CursorMut<'_, 'a, T, Tag> {
        CursorMut {
            current: self.first,
            list: self,
        }
    }

    /// Returns a cursor past the last item.
    pub fn cursor_end(&mut self) -> CursorMut<'_, 'a, T, Tag> {
        CursorMut {
            current: None,
            list: self,
        }
    }

    /// Returns a cursor at `item`.
    ///
    /// # Safety
    ///
    /// `item` must be in this list.
    pub unsafe fn cursor_at(&mut self, item: &'a T) -> CursorMut<'_, 'a, T, Tag> {
        CursorMut {
            current: Some(NonNull::from(item)),
            list: self,
        }
    }

    fn link(&mut self, prev: Ptr<T>, new: &'a T, next: Ptr<T>) {
        assert!(!new.list_link().is_linked(), "item is already in a list");
        new.list_link().set(prev, next);
        self.connect(prev, Some(NonNull::from(new)));
        self.connect(Some(NonNull::from(new)), next);
    }

    fn unlink(&mut self, old: &T) {
        let link = old.list_link();
        self.connect(link.prev.get(), link.next.get());
        link.reset();
    }

    /// Makes two neighbors point at each other, with `None` for the list.
    fn connect(&mut self, prev: Ptr<T>, next: Ptr<T>) {
        match prev {
            Some(prev) => item(prev).list_link().next.set(next),
            None => self.first = next,
        }
        match next {
            Some(next) => item(next).list_link().prev.set(prev),
            None => self.last = prev,
        }
    }
}

/// Returns the item behind a pointer from a list or one of its links.
fn item<'a, T>(ptr: NonNull<T>) -> &'a T {
    // SAFETY: Lists only store pointers to items that are borrowed for longer
    // than the list lives, and unlink an item before they let go of it.
    unsafe { ptr.as_ref() }
}

impl<T: ListLinked<Tag>, Tag> Drop for List<'_, T, Tag> {
    fn drop(&mut self) {
        self.clear();
    }
}

impl<T: ListLinked<Tag>, Tag> Default for List<'_, T, Tag> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: ListLinked<Tag> + fmt::Debug, Tag> fmt::Debug for List<'_, T, Tag> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self).finish()
    }
}

impl<'s, 'a, T: ListLinked<Tag>, Tag> IntoIterator for &'s List<'a, T, Tag> {
    type Item = &'a T;
    type IntoIter = ListIter<'s, 'a, T, Tag>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The iterator of [`List::iter`].
pub struct ListIter<'s, 'a, T: ListLinked<Tag>, Tag> {
    front: Ptr<T>,
    back: Ptr<T>,
    list: PhantomData<&'s List<'a, T, Tag>>,
}

impl<'a, T: ListLinked<Tag>, Tag> Iterator for ListIter<'_, 'a, T, Tag> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        let current = self.front?;
        if self.front == self.back {
            (self.front, self.back) = (None, None);
        } else {
            self.front = item(current).list_link().next.get();
        }
        Some(item(current))
    }
}

impl<'a, T: ListLinked<Tag>, Tag> DoubleEndedIterator for ListIter<'_, 'a, T, Tag> {
    fn next_back(&mut self) -> Option<&'a T> {
        let current = self.back?;
        if self.front == self.back {
            (self.front, self.back) = (None, None);
        } else {
            self.back = item(current).list_link().prev.get();
        }
        Some(item(current))
    }
}

impl<T: ListLinked<Tag>, Tag> fmt::Debug for ListIter<'_, '_, T, Tag> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListIter").finish_non_exhaustive()
    }
}

/// A position in a [`List`]: at an item or past the last one.
pub struct CursorMut<'s, 'a, T: ListLinked<Tag>, Tag> {
    current: Ptr<T>,
    list: &'s mut List<'a, T, Tag>,
}

impl<'a, T: ListLinked<Tag>, Tag> CursorMut<'_, 'a, T, Tag> {
    pub fn current(&self) -> Option<&'a T> {
        self.current.map(item)
    }

    /// Moves to the next item, or from the end to the first item.
    pub fn move_next(&mut self) {
        self.current = match self.current {
            Some(current) => item(current).list_link().next.get(),
            None => self.list.first,
        };
    }

    /// Moves to the previous item, or from the first item to the end.
    pub fn move_prev(&mut self) {
        self.current = self.prev();
    }

    fn prev(&self) -> Ptr<T> {
        match self.current {
            Some(current) => item(current).list_link().prev.get(),
            None => self.list.last,
        }
    }

    /// Adds an item before the cursor, which stays where it is.
    #[doc(alias = "insert")]
    pub fn insert_before(&mut self, item: &'a T) {
        self.list.link(self.prev(), item, self.current);
    }

    /// Removes the item at the cursor and moves to the next one.
    pub fn remove_current(&mut self) -> Option<&'a T> {
        let removed = self.current()?;
        self.move_next();
        self.list.unlink(removed);
        Some(removed)
    }

    /// Moves every item of `other` before the cursor.
    #[doc(alias = "splice")]
    pub fn splice_before(&mut self, other: &mut List<'a, T, Tag>) {
        let (Some(first), Some(last)) = (other.first.take(), other.last.take()) else {
            return;
        };
        self.list.connect(self.prev(), Some(first));
        self.list.connect(Some(last), self.current);
    }

    /// Splits off the items before the cursor.
    pub fn split_before(&mut self) -> List<'a, T, Tag> {
        let Some(last) = self.prev() else {
            return List::new();
        };
        let mut before = List::new();
        before.first = self.list.first;
        before.connect(Some(last), None);
        self.list.connect(None, self.current);
        before
    }
}

impl<T: ListLinked<Tag>, Tag> fmt::Debug for CursorMut<'_, '_, T, Tag> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CursorMut").finish_non_exhaustive()
    }
}
