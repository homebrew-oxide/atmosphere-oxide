// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Queues that share the memory for their values.

use crate::arena::{Arena, Link, Slot};

/// The memory for the values of all queues.
#[derive(Debug)]
pub struct QueuePool<T: 'static> {
    nodes: Arena<Node<T>>,
}

/// A value and its place in the queue.
#[derive(Debug)]
pub struct Node<T> {
    value: T,
    next: Link,
}

/// The first and the last value in a [`QueuePool`]. All calls for a queue need the
/// same pool.
#[derive(Debug)]
pub struct Queue {
    first: Link,
    last: Link,
}

impl Queue {
    pub const fn new() -> Self {
        Self {
            first: Link::NONE,
            last: Link::NONE,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.first.get().is_none()
    }
}

impl Default for Queue {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> QueuePool<T> {
    /// Uses vacant slots as storage.
    pub fn new(slots: &'static mut [Slot<Node<T>>]) -> Self {
        Self {
            nodes: Arena::new(slots),
        }
    }

    /// Adds a value at the end. Returns false if there is no memory left.
    pub fn push(&mut self, queue: &mut Queue, value: T) -> bool {
        let node = Node {
            value,
            next: Link::NONE,
        };
        let Some(index) = self.nodes.insert(node) else {
            return false;
        };
        match queue.last.get() {
            Some(last) => self.nodes.at_mut(last).next = index.into(),
            None => queue.first = index.into(),
        }
        queue.last = index.into();
        true
    }

    /// Takes the first value.
    pub fn pop(&mut self, queue: &mut Queue) -> Option<T> {
        let node = self.nodes.remove(queue.first.get()?);
        queue.first = node.next;
        if queue.is_empty() {
            queue.last = Link::NONE;
        }
        Some(node.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::leak_slots;

    #[test]
    fn queues_share_the_memory() {
        let mut pool = QueuePool::new(leak_slots(3));
        let (mut a, mut b) = (Queue::new(), Queue::new());
        assert!(pool.push(&mut a, 1));
        assert!(pool.push(&mut b, 10));
        assert!(pool.push(&mut a, 2));
        assert!(!pool.push(&mut b, 11));
        assert_eq!(pool.pop(&mut a), Some(1));
        assert!(pool.push(&mut b, 12));
        assert_eq!(pool.pop(&mut b), Some(10));
        assert_eq!(pool.pop(&mut b), Some(12));
        assert_eq!(pool.pop(&mut b), None);
        assert!(pool.push(&mut b, 13));
        assert!(!b.is_empty());
        assert_eq!(pool.pop(&mut a), Some(2));
        assert!(a.is_empty());
        assert_eq!(pool.pop(&mut b), Some(13));
    }
}
