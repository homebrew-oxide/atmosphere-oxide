// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sorts lists whose elements know the index of the next one. This takes no more memory.

use core::cmp::Ordering;

use super::table::NONE;

pub trait LinkedList {
    fn next(&self, index: u32) -> u32;
    fn set_next(&mut self, index: u32, next: u32);
    fn compare(&self, left: u32, right: u32) -> Ordering;
}

/// Sorts a list and returns its new first element. Equal elements keep their order.
///
/// This takes few comparisons if long parts of the list are in order already.
pub fn sort(list: &mut impl LinkedList, first: u32) -> u32 {
    // An element at `n` is a sorted list out of 2^n parts. Those behind it come later.
    let mut sorted = [NONE; u32::BITS as usize + 1];
    let mut rest = first;
    while rest != NONE {
        let mut part;
        (part, rest) = split_sorted(list, rest);
        let mut slot = 0;
        while sorted[slot] != NONE {
            part = merge(list, core::mem::replace(&mut sorted[slot], NONE), part);
            slot += 1;
        }
        sorted[slot] = part;
    }
    sorted
        .into_iter()
        .fold(NONE, |later, earlier| merge(list, earlier, later))
}

/// Cuts a list after the elements at its start that are in order. Returns both parts.
fn split_sorted(list: &mut impl LinkedList, first: u32) -> (u32, u32) {
    let mut last = first;
    loop {
        let next = list.next(last);
        if next == NONE || list.compare(last, next).is_gt() {
            list.set_next(last, NONE);
            return (first, next);
        }
        last = next;
    }
}

/// Joins two sorted lists. Where elements are equal, those of the first list stay in front.
fn merge(list: &mut impl LinkedList, mut earlier: u32, mut later: u32) -> u32 {
    let mut first = NONE;
    let mut last = NONE;
    while earlier != NONE && later != NONE {
        let source = match list.compare(earlier, later) {
            Ordering::Greater => &mut later,
            _ => &mut earlier,
        };
        let index = *source;
        *source = list.next(index);
        match last {
            NONE => first = index,
            _ => list.set_next(last, index),
        }
        last = index;
    }
    // At most one list is left, and the end mark is the largest number.
    let rest = earlier.min(later);
    match last {
        NONE => first = rest,
        _ => list.set_next(last, rest),
    }
    first
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::*;

    struct Numbers {
        values: Vec<u32>,
        next: Vec<u32>,
    }

    impl LinkedList for Numbers {
        fn next(&self, index: u32) -> u32 {
            self.next[index as usize]
        }

        fn set_next(&mut self, index: u32, next: u32) {
            self.next[index as usize] = next;
        }

        fn compare(&self, left: u32, right: u32) -> Ordering {
            self.values[left as usize].cmp(&self.values[right as usize])
        }
    }

    fn check(values: Vec<u32>) {
        let count = values.len() as u32;
        let next = (1..count).chain([NONE]).take(values.len()).collect();
        let mut list = Numbers { values, next };

        let mut expected: Vec<u32> = (0..count).collect();
        expected.sort_by_key(|index| list.values[*index as usize]);

        let first = sort(&mut list, if count == 0 { NONE } else { 0 });
        let present = |index: &u32| *index != NONE;
        let sorted = core::iter::successors(Some(first).filter(present), |index| {
            Some(list.next(*index)).filter(present)
        });
        let sorted: Vec<u32> = sorted.collect();
        assert_eq!(sorted, expected);
    }

    #[test]
    fn sorting_is_stable() {
        let mut state = 1u32;
        let mut random = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state >> 16
        };
        check(Vec::new());
        for count in 1..300 {
            check((0..count).map(|_| random() % (count / 3 + 1)).collect());
        }
        check((0..1000).collect());
        check((0..1000).rev().collect());
        check((0..1000).map(|index| index % 100).collect());
    }
}
