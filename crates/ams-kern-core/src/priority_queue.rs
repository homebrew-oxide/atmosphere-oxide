// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The queues of threads that can run.
//!
//! Each core has a queue with the threads that are scheduled on it and one with
//! the threads that it could take over from other cores. A runnable thread is in
//! exactly one queue of every core in its affinity mask, so one link for each
//! core is enough.

use crate::arena::{Index, Link};
use crate::cpu::{CoreId, CoreMask, NUM_CORES, NUM_PRIORITIES, Priority};

/// The neighbors of a thread in a queue of one core.
#[derive(Clone, Copy, Debug)]
pub(crate) struct QueueLink {
    prev: Link,
    next: Link,
}

impl QueueLink {
    pub const UNLINKED: Self = Self {
        prev: Link::NONE,
        next: Link::NONE,
    };
}

/// Where a thread is in the queues.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Placement {
    pub priority: Priority,
    /// The core on which the thread is scheduled, if any.
    pub core: Option<CoreId>,
    pub affinity: CoreMask,
}

/// Access to the queued threads.
pub(crate) trait Members {
    fn placement(&self, index: Index) -> Placement;
    fn link(&self, index: Index, core: CoreId) -> QueueLink;
    fn link_mut(&mut self, index: Index, core: CoreId) -> &mut QueueLink;
}

/// The end of a queue at which a thread is added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Front,
    Back,
}

/// The queues for all cores and priorities, either of scheduled threads or of
/// suggested ones.
#[derive(Debug)]
struct Queues {
    /// The first and the last thread, as the neighbors of the end.
    ends: [[QueueLink; NUM_CORES]; NUM_PRIORITIES],
    /// A bit for each priority with a thread. Bit 0 is the highest priority.
    available: [u64; NUM_CORES],
}

impl Queues {
    const fn new() -> Self {
        Self {
            ends: [[QueueLink::UNLINKED; NUM_CORES]; NUM_PRIORITIES],
            available: [0; NUM_CORES],
        }
    }

    fn neighbor<'a>(
        &'a mut self,
        members: &'a mut impl Members,
        link: Link,
        priority: Priority,
        core: CoreId,
    ) -> &'a mut QueueLink {
        match link.get() {
            Some(index) => members.link_mut(index, core),
            None => &mut self.ends[priority.index()][core.index()],
        }
    }

    fn add(
        &mut self,
        members: &mut impl Members,
        index: Index,
        priority: Priority,
        core: CoreId,
        end: End,
    ) {
        if priority > Priority::LOWEST {
            return;
        }
        let ends = self.ends[priority.index()][core.index()];
        let link = match end {
            End::Front => QueueLink {
                prev: Link::NONE,
                next: ends.next,
            },
            End::Back => QueueLink {
                prev: ends.prev,
                next: Link::NONE,
            },
        };
        *members.link_mut(index, core) = link;
        self.neighbor(members, link.prev, priority, core).next = index.into();
        self.neighbor(members, link.next, priority, core).prev = index.into();
        self.available[core.index()] |= 1 << priority.index();
    }

    fn remove(
        &mut self,
        members: &mut impl Members,
        index: Index,
        priority: Priority,
        core: CoreId,
    ) {
        if priority > Priority::LOWEST {
            return;
        }
        let QueueLink { prev, next } =
            core::mem::replace(members.link_mut(index, core), QueueLink::UNLINKED);
        self.neighbor(members, prev, priority, core).next = next;
        self.neighbor(members, next, priority, core).prev = prev;
        if self.front_at(core, priority).is_none() {
            self.available[core.index()] &= !(1 << priority.index());
        }
    }

    fn front_at(&self, core: CoreId, priority: Priority) -> Option<Index> {
        self.ends.get(priority.index())?[core.index()].next.get()
    }

    fn front_from(&self, core: CoreId, first: u32) -> Option<Index> {
        let candidates = self.available[core.index()] & u64::MAX.checked_shl(first).unwrap_or(0);
        let priority = Priority::from_index(candidates.trailing_zeros());
        self.front_at(core, priority)
    }

    fn front(&self, core: CoreId) -> Option<Index> {
        self.front_from(core, 0)
    }

    fn next(&self, members: &impl Members, core: CoreId, index: Index) -> Option<Index> {
        let next = members.link(index, core).next.get();
        next.or_else(|| {
            let priority = members.placement(index).priority;
            self.front_from(core, priority.index() as u32 + 1)
        })
    }
}

/// The queues of threads that can run.
#[derive(Debug)]
#[doc(alias = "KPriorityQueue")]
pub(crate) struct PriorityQueue {
    scheduled: Queues,
    suggested: Queues,
}

impl PriorityQueue {
    pub const fn new() -> Self {
        Self {
            scheduled: Queues::new(),
            suggested: Queues::new(),
        }
    }

    /// Returns the first thread that is scheduled on a core.
    pub fn scheduled_front(&self, core: CoreId) -> Option<Index> {
        self.scheduled.front(core)
    }

    pub fn scheduled_front_at(&self, core: CoreId, priority: Priority) -> Option<Index> {
        self.scheduled.front_at(core, priority)
    }

    pub fn scheduled_next(
        &self,
        members: &impl Members,
        core: CoreId,
        index: Index,
    ) -> Option<Index> {
        self.scheduled.next(members, core, index)
    }

    /// Returns the first thread that a core could take over.
    pub fn suggested_front(&self, core: CoreId) -> Option<Index> {
        self.suggested.front(core)
    }

    pub fn suggested_front_at(&self, core: CoreId, priority: Priority) -> Option<Index> {
        self.suggested.front_at(core, priority)
    }

    pub fn suggested_next(
        &self,
        members: &impl Members,
        core: CoreId,
        index: Index,
    ) -> Option<Index> {
        self.suggested.next(members, core, index)
    }

    pub fn same_priority_next(
        &self,
        members: &impl Members,
        core: CoreId,
        index: Index,
    ) -> Option<Index> {
        members.link(index, core).next.get()
    }

    fn add(&mut self, members: &mut impl Members, index: Index, end: End) {
        let placement = members.placement(index);
        let mut others = placement.affinity;
        if let Some(core) = placement.core {
            self.scheduled
                .add(members, index, placement.priority, core, end);
            others.remove(core);
        }
        for core in others.iter() {
            self.suggested
                .add(members, index, placement.priority, core, End::Back);
        }
    }

    /// Adds a thread that became runnable.
    pub fn push_back(&mut self, members: &mut impl Members, index: Index) {
        self.add(members, index, End::Back);
    }

    /// Removes a thread from the queues for `old`.
    pub fn remove(&mut self, members: &mut impl Members, index: Index, old: Placement) {
        for core in old.affinity.iter() {
            if Some(core) != old.core {
                self.suggested.remove(members, index, old.priority, core);
            }
        }
        if let Some(core) = old.core {
            self.scheduled.remove(members, index, old.priority, core);
        }
    }

    /// Moves a thread behind all others with its priority. Returns the first
    /// one of them.
    pub fn move_to_scheduled_back(
        &mut self,
        members: &mut impl Members,
        index: Index,
    ) -> Option<Index> {
        let Placement { priority, core, .. } = members.placement(index);
        let core = core?;
        self.scheduled.remove(members, index, priority, core);
        self.scheduled
            .add(members, index, priority, core, End::Back);
        self.scheduled.front_at(core, priority)
    }

    /// Moves a thread to the queues for its new priority. A running thread goes
    /// to the front, so that it does not lose its time.
    pub fn change_priority(
        &mut self,
        members: &mut impl Members,
        index: Index,
        old_priority: Priority,
        is_running: bool,
    ) {
        let old = Placement {
            priority: old_priority,
            ..members.placement(index)
        };
        self.remove(members, index, old);
        let end = if is_running { End::Front } else { End::Back };
        self.add(members, index, end);
    }

    /// Moves a thread to the queues for its new affinity mask.
    pub fn change_affinity(
        &mut self,
        members: &mut impl Members,
        index: Index,
        old_affinity: CoreMask,
        old_core: Option<CoreId>,
    ) {
        let new = members.placement(index);
        let old = Placement {
            core: old_core.filter(|&core| old_affinity.contains(core)),
            affinity: old_affinity,
            ..new
        };
        self.remove(members, index, old);
        for core in new.affinity.iter() {
            let queues = if Some(core) == new.core {
                &mut self.scheduled
            } else {
                &mut self.suggested
            };
            queues.add(members, index, new.priority, core, End::Back);
        }
    }

    /// Moves a thread to the queues for its new core.
    pub fn change_core(
        &mut self,
        members: &mut impl Members,
        index: Index,
        old_core: Option<CoreId>,
        to_front: bool,
    ) {
        let Placement { priority, core, .. } = members.placement(index);
        if old_core == core {
            return;
        }
        if let Some(old) = old_core {
            self.scheduled.remove(members, index, priority, old);
        }
        if let Some(new) = core {
            self.suggested.remove(members, index, priority, new);
            let end = if to_front { End::Front } else { End::Back };
            self.scheduled.add(members, index, priority, new, end);
        }
        if let Some(old) = old_core {
            self.suggested.add(members, index, priority, old, End::Back);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::{Arena, leak_slots};

    struct Member {
        placement: Placement,
        links: [QueueLink; NUM_CORES],
    }

    impl Members for Arena<Member> {
        fn placement(&self, index: Index) -> Placement {
            self.at(index).placement
        }

        fn link(&self, index: Index, core: CoreId) -> QueueLink {
            self.at(index).links[core.index()]
        }

        fn link_mut(&mut self, index: Index, core: CoreId) -> &mut QueueLink {
            &mut self.at_mut(index).links[core.index()]
        }
    }

    fn core(index: usize) -> CoreId {
        CoreId::new(index).unwrap()
    }

    fn add(
        queue: &mut PriorityQueue,
        members: &mut Arena<Member>,
        priority: i32,
        on: usize,
        affinity: u64,
    ) -> Index {
        let member = Member {
            placement: Placement {
                priority: Priority::new(priority).unwrap_or(Priority::IDLE),
                core: Some(core(on)),
                affinity: CoreMask::from_bits_truncate(affinity),
            },
            links: [QueueLink::UNLINKED; NUM_CORES],
        };
        let index = members.insert(member).unwrap();
        queue.push_back(members, index);
        index
    }

    fn scheduled(queue: &PriorityQueue, members: &Arena<Member>, on: usize) -> Vec<Index> {
        let core = core(on);
        let next = |&index: &Index| queue.scheduled_next(members, core, index);
        std::iter::successors(queue.scheduled_front(core), next).collect()
    }

    fn suggested(queue: &PriorityQueue, members: &Arena<Member>, on: usize) -> Vec<Index> {
        let core = core(on);
        let next = |&index: &Index| queue.suggested_next(members, core, index);
        std::iter::successors(queue.suggested_front(core), next).collect()
    }

    #[test]
    fn orders_by_priority_then_age() {
        let mut queue = PriorityQueue::new();
        let mut members = Arena::new(leak_slots(8));
        let low = add(&mut queue, &mut members, 63, 0, 0b0001);
        let a = add(&mut queue, &mut members, 44, 0, 0b0011);
        let b = add(&mut queue, &mut members, 44, 0, 0b0001);
        let high = add(&mut queue, &mut members, 0, 0, 0b0001);
        let idle = add(&mut queue, &mut members, 64, 0, 0b0001);
        assert_eq!(scheduled(&queue, &members, 0), [high, a, b, low]);
        assert_eq!(suggested(&queue, &members, 1), [a]);

        assert_eq!(queue.move_to_scheduled_back(&mut members, a), Some(b));
        assert_eq!(scheduled(&queue, &members, 0), [high, b, a, low]);
        assert_eq!(queue.same_priority_next(&members, core(0), b), Some(a));
        assert_eq!(queue.same_priority_next(&members, core(0), a), None);

        let placement = members.placement(idle);
        queue.remove(&mut members, idle, placement);
        let placement = members.placement(b);
        queue.remove(&mut members, b, placement);
        assert_eq!(scheduled(&queue, &members, 0), [high, a, low]);
        assert_eq!(
            queue.scheduled_front_at(core(0), Priority::LOWEST),
            Some(low)
        );
        assert_eq!(queue.scheduled_front_at(core(0), Priority::IDLE), None);
    }

    #[test]
    fn running_threads_keep_the_front_on_a_priority_change() {
        let mut queue = PriorityQueue::new();
        let mut members = Arena::new(leak_slots(4));
        let a = add(&mut queue, &mut members, 20, 0, 0b0001);
        let b = add(&mut queue, &mut members, 30, 0, 0b0001);
        for (is_running, expected) in [(true, [b, a]), (false, [a, b])] {
            let old = members.placement(b).priority;
            members.at_mut(b).placement.priority = Priority::new(20).unwrap();
            queue.change_priority(&mut members, b, old, is_running);
            assert_eq!(scheduled(&queue, &members, 0), expected);
        }
    }

    #[test]
    fn moves_between_cores() {
        let mut queue = PriorityQueue::new();
        let mut members = Arena::new(leak_slots(4));
        let a = add(&mut queue, &mut members, 20, 0, 0b0111);
        let b = add(&mut queue, &mut members, 20, 1, 0b0010);

        members.at_mut(a).placement.core = Some(core(1));
        queue.change_core(&mut members, a, Some(core(0)), true);
        assert_eq!(scheduled(&queue, &members, 1), [a, b]);
        assert_eq!(suggested(&queue, &members, 0), [a]);

        members.at_mut(a).placement.core = None;
        queue.change_core(&mut members, a, Some(core(1)), false);
        assert_eq!(scheduled(&queue, &members, 1), [b]);
        for on in 0..3 {
            assert_eq!(suggested(&queue, &members, on), [a]);
        }

        let old = members.placement(a).affinity;
        members.at_mut(a).placement.core = Some(core(3));
        members.at_mut(a).placement.affinity = CoreMask::only(core(3));
        queue.change_affinity(&mut members, a, old, None);
        assert_eq!(scheduled(&queue, &members, 3), [a]);
        assert!((0..3).all(|on| suggested(&queue, &members, on).is_empty()));
    }
}
