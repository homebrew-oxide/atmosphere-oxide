// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory for the values in the queues of objects.

use core::mem;

use ams_kern_base::cell::{SchedulerCell, Token};
use ams_kern_base::sched;
use ams_kern_core::arena::Slot;
use ams_kern_core::queue::{Node, Queue, QueuePool};

/// The memory for all queues with values of one type.
#[derive(Debug)]
pub(crate) struct Pool<T: 'static>(SchedulerCell<Option<QueuePool<T>>>);

impl<T: Send> Pool<T> {
    pub const fn new() -> Self {
        Self(SchedulerCell::new(None))
    }

    pub fn initialize(&self, memory: &'static mut [Slot<Node<T>>]) {
        let mut guard = sched::lock();
        *self.0.borrow_mut(guard.split().1) = Some(QueuePool::new(memory));
    }

    /// Adds a value at the end. Returns false if there is no memory left.
    pub fn push(&self, token: &mut Token, queue: &SchedulerCell<Queue>, value: T) -> bool {
        self.with(token, queue, |pool, queue| pool.push(queue, value))
            .unwrap_or(false)
    }

    /// Takes the first value.
    pub fn pop(&self, token: &mut Token, queue: &SchedulerCell<Queue>) -> Option<T> {
        self.with(token, queue, QueuePool::pop).flatten()
    }

    /// Calls `visit` with every value.
    pub fn for_each(&self, token: &mut Token, queue: &SchedulerCell<Queue>, visit: impl FnMut(&T)) {
        let _ = self.with(token, queue, |pool, queue| pool.iter(queue).for_each(visit));
    }

    /// Only one cell can be borrowed at a time, so the queue leaves its own.
    fn with<R>(
        &self,
        token: &mut Token,
        queue: &SchedulerCell<Queue>,
        change: impl FnOnce(&mut QueuePool<T>, &mut Queue) -> R,
    ) -> Option<R> {
        let mut taken = mem::take(queue.borrow_mut(token));
        let result = (self.0.borrow_mut(token).as_mut()).map(|pool| change(pool, &mut taken));
        *queue.borrow_mut(token) = taken;
        result
    }
}
