// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// A queue of at most `N` entries.
#[derive(Debug)]
pub(crate) struct Queue<T, const N: usize> {
    entries: [Option<T>; N],
    start: usize,
    len: usize,
}

impl<T: Copy, const N: usize> Queue<T, N> {
    pub const fn new() -> Self {
        Self {
            entries: [None; N],
            start: 0,
            len: 0,
        }
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    /// Adds an entry and returns whether there was room for it.
    pub fn push(&mut self, entry: T) -> bool {
        if self.len == N {
            return false;
        }
        self.entries[(self.start + self.len) % N] = Some(entry);
        self.len += 1;
        true
    }

    pub fn front(&self) -> Option<T> {
        self.entries[self.start]
    }

    pub fn pop(&mut self) -> Option<T> {
        let entry = self.entries[self.start].take()?;
        self.start = (self.start + 1) % N;
        self.len -= 1;
        Some(entry)
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.entries.iter().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_in_first_out() {
        let mut queue = Queue::<u32, 3>::new();
        assert_eq!(queue.pop(), None);
        for round in 0..5 {
            assert!(queue.push(round));
            assert!(queue.push(round + 10));
            assert_eq!(queue.front(), Some(round));
            assert_eq!(queue.pop(), Some(round));
            assert_eq!(queue.pop(), Some(round + 10));
        }
        assert!(queue.push(1) && queue.push(2) && queue.push(3));
        assert!(!queue.push(4));
        assert_eq!(queue.len(), 3);
        assert_eq!(queue.iter().sum::<u32>(), 6);
    }
}
