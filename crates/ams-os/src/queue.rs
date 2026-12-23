// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Queues between threads. The storage for the messages is part of the queue.

use core::fmt;

use ams_util::TimeSpan;

use crate::ClearMode;
use crate::multi_wait::{MultiWaitHolder, Source, WaitableQueue};
use crate::sync::{BusyMutex, Condition, LightEvent, Mutex, MutexGuard};
use crate::tick::Deadline;
use crate::waiters::WaiterList;

#[doc(alias = "MessageQueueHelper")]
struct Ring<T, const N: usize> {
    messages: [Option<T>; N],
    first: usize,
    count: usize,
}

impl<T, const N: usize> Ring<T, N> {
    const fn new() -> Self {
        assert!(N > 0, "a queue without room");
        Self {
            messages: [const { None }; N],
            first: 0,
            count: 0,
        }
    }

    fn is_full(&self) -> bool {
        self.count == N
    }

    #[doc(alias = "EnqueueUnsafe")]
    fn push_back(&mut self, message: T) {
        self.messages[(self.first + self.count) % N] = Some(message);
        self.count += 1;
    }

    #[doc(alias = "JamUnsafe")]
    fn push_front(&mut self, message: T) {
        self.first = (self.first + N - 1) % N;
        self.messages[self.first] = Some(message);
        self.count += 1;
    }

    #[doc(alias = "DequeueUnsafe")]
    fn pop_front(&mut self) -> Option<T> {
        let message = self.messages[self.first].take()?;
        self.first = (self.first + 1) % N;
        self.count -= 1;
        Some(message)
    }

    #[doc(alias = "PeekUnsafe")]
    fn front(&self) -> Option<&T> {
        self.messages[self.first].as_ref()
    }
}

struct State<T, const N: usize> {
    ring: Ring<T, N>,
    not_empty_waiters: WaiterList,
    not_full_waiters: WaiterList,
}

/// What a thread waits for at a queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "MessageQueueWaitType")]
pub(crate) enum QueueEnd {
    NotEmpty,
    NotFull,
}

/// A queue of up to `N` messages.
#[doc(alias = "MessageQueueType")]
pub struct MessageQueue<T, const N: usize> {
    state: Mutex<State<T, N>>,
    not_empty: Condition,
    not_full: Condition,
}

impl<T, const N: usize> MessageQueue<T, N> {
    #[doc(alias = "InitializeMessageQueue")]
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                ring: Ring::new(),
                not_empty_waiters: WaiterList::new(),
                not_full_waiters: WaiterList::new(),
            }),
            not_empty: Condition::new(),
            not_full: Condition::new(),
        }
    }

    /// Locks the state as soon as `is_ready` is true. Fails when the time is up. There is no end
    /// without a deadline.
    fn lock_when(
        &self,
        condition: &Condition,
        deadline: Option<Deadline>,
        is_ready: impl Fn(&Ring<T, N>) -> bool,
    ) -> Option<MutexGuard<'_, State<T, N>>> {
        let mut state = self.state.lock();
        while !is_ready(&state.ring) {
            match deadline {
                None => state.wait(condition),
                Some(deadline) if deadline.has_passed() => return None,
                Some(deadline) => {
                    state.wait_until(condition, deadline);
                }
            }
        }
        Some(state)
    }

    fn put(
        &self,
        message: T,
        deadline: Option<Deadline>,
        push: impl FnOnce(&mut Ring<T, N>, T),
    ) -> Result<(), T> {
        let Some(mut state) = self.lock_when(&self.not_full, deadline, |ring| !ring.is_full())
        else {
            return Err(message);
        };
        push(&mut state.ring, message);
        self.not_empty.notify_all();
        state.not_empty_waiters.wake_all();
        Ok(())
    }

    fn get(&self, deadline: Option<Deadline>) -> Option<T> {
        let mut state = self.lock_when(&self.not_empty, deadline, |ring| ring.count > 0)?;
        let message = state.ring.pop_front();
        self.not_full.notify_all();
        state.not_full_waiters.wake_all();
        message
    }

    /// Adds a message at the end. Waits while the queue is full.
    #[doc(alias = "SendMessageQueue")]
    pub fn send(&self, message: T) {
        let _ = self.put(message, None, Ring::push_back);
    }

    /// Adds a message at the end, or returns it if the queue is full.
    #[doc(alias = "TrySendMessageQueue")]
    pub fn try_send(&self, message: T) -> Result<(), T> {
        self.send_timeout(message, TimeSpan::ZERO)
    }

    /// Like [`Self::send`], and returns the message when the time is up.
    #[doc(alias = "TimedSendMessageQueue")]
    pub fn send_timeout(&self, message: T, timeout: TimeSpan) -> Result<(), T> {
        self.put(message, Some(Deadline::after(timeout)), Ring::push_back)
    }

    /// Adds a message before all others. Waits while the queue is full.
    #[doc(alias = "JamMessageQueue")]
    pub fn send_first(&self, message: T) {
        let _ = self.put(message, None, Ring::push_front);
    }

    /// Adds a message before all others, or returns it if the queue is full.
    #[doc(alias = "TryJamMessageQueue")]
    pub fn try_send_first(&self, message: T) -> Result<(), T> {
        self.send_first_timeout(message, TimeSpan::ZERO)
    }

    /// Like [`Self::send_first`], and returns the message when the time is up.
    #[doc(alias = "TimedJamMessageQueue")]
    pub fn send_first_timeout(&self, message: T, timeout: TimeSpan) -> Result<(), T> {
        self.put(message, Some(Deadline::after(timeout)), Ring::push_front)
    }

    /// Takes the first message. Waits while the queue is empty.
    #[doc(alias = "ReceiveMessageQueue")]
    pub fn receive(&self) -> T {
        self.get(None).expect("a wait without end")
    }

    /// Takes the first message if there is one.
    #[doc(alias = "TryReceiveMessageQueue")]
    pub fn try_receive(&self) -> Option<T> {
        self.receive_timeout(TimeSpan::ZERO)
    }

    /// Like [`Self::receive`], and returns `None` when the time is up.
    #[doc(alias = "TimedReceiveMessageQueue")]
    pub fn receive_timeout(&self, timeout: TimeSpan) -> Option<T> {
        self.get(Some(Deadline::after(timeout)))
    }

    fn look(&self, deadline: Option<Deadline>) -> Option<T>
    where
        T: Clone,
    {
        let state = self.lock_when(&self.not_empty, deadline, |ring| ring.count > 0)?;
        state.ring.front().cloned()
    }

    /// Copies the first message without taking it. Waits while the queue is empty.
    #[doc(alias = "PeekMessageQueue")]
    pub fn peek(&self) -> T
    where
        T: Clone,
    {
        self.look(None).expect("a wait without end")
    }

    /// Copies the first message if there is one.
    #[doc(alias = "TryPeekMessageQueue")]
    pub fn try_peek(&self) -> Option<T>
    where
        T: Clone,
    {
        self.peek_timeout(TimeSpan::ZERO)
    }

    /// Like [`Self::peek`], and returns `None` when the time is up.
    #[doc(alias = "TimedPeekMessageQueue")]
    pub fn peek_timeout(&self, timeout: TimeSpan) -> Option<T>
    where
        T: Clone,
    {
        self.look(Some(Deadline::after(timeout)))
    }
}

impl<T: Send, const N: usize> MessageQueue<T, N> {
    /// Waits until there is a message, together with other objects.
    #[doc(alias = "MessageQueueWaitType::ForNotEmpty")]
    pub fn not_empty(&self) -> MultiWaitHolder<'_> {
        MultiWaitHolder::new(Source::Queue(self, QueueEnd::NotEmpty))
    }

    /// Waits until there is room for a message, together with other objects.
    #[doc(alias = "MessageQueueWaitType::ForNotFull")]
    pub fn not_full(&self) -> MultiWaitHolder<'_> {
        MultiWaitHolder::new(Source::Queue(self, QueueEnd::NotFull))
    }
}

impl<T: Send, const N: usize> WaitableQueue for MessageQueue<T, N> {
    fn access(&self, end: QueueEnd, f: &mut dyn FnMut(&mut WaiterList, bool)) {
        let state = &mut *self.state.lock();
        match end {
            QueueEnd::NotEmpty => f(&mut state.not_empty_waiters, state.ring.count > 0),
            QueueEnd::NotFull => f(&mut state.not_full_waiters, !state.ring.is_full()),
        }
    }
}

impl<T, const N: usize> Default for MessageQueue<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const N: usize> fmt::Debug for MessageQueue<T, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MessageQueue").finish_non_exhaustive()
    }
}

/// A [`MessageQueue`] that needs the kernel only when a thread has to wait.
///
/// A [`MultiWaitHolder`] cannot wait for it.
#[doc(alias = "LightMessageQueueType")]
pub struct LightMessageQueue<T, const N: usize> {
    ring: BusyMutex<Ring<T, N>>,
    not_empty: LightEvent,
    not_full: LightEvent,
}

impl<T, const N: usize> LightMessageQueue<T, N> {
    #[doc(alias = "InitializeLightMessageQueue")]
    pub const fn new() -> Self {
        Self {
            ring: BusyMutex::new(Ring::new()),
            not_empty: LightEvent::new(false, ClearMode::Manual),
            not_full: LightEvent::new(true, ClearMode::Manual),
        }
    }

    /// Calls `attempt` until it succeeds or the time is up. A failed attempt has to clear `event`.
    fn retry<R, E>(
        event: &LightEvent,
        deadline: Option<Deadline>,
        mut attempt: impl FnMut() -> Result<R, E>,
    ) -> Result<R, E> {
        loop {
            let error = match attempt() {
                Ok(value) => return Ok(value),
                Err(error) => error,
            };
            match deadline {
                None => event.wait(),
                Some(deadline) if deadline.has_passed() => return Err(error),
                Some(deadline) => {
                    event.wait_until(deadline);
                }
            }
        }
    }

    fn put(
        &self,
        message: T,
        deadline: Option<Deadline>,
        push: impl Fn(&mut Ring<T, N>, T),
    ) -> Result<(), T> {
        let mut message = Some(message);
        let result = Self::retry(&self.not_full, deadline, || {
            let mut ring = self.ring.lock();
            if ring.is_full() {
                self.not_full.clear();
                return Err(());
            }
            if let Some(message) = message.take() {
                push(&mut ring, message);
            }
            Ok(())
        });
        match (result, message) {
            (Err(()), Some(message)) => Err(message),
            _ => {
                self.not_empty.signal();
                Ok(())
            }
        }
    }

    fn get(&self, deadline: Option<Deadline>) -> Option<T> {
        let message = self.retry_front(deadline, Ring::pop_front)?;
        self.not_full.signal();
        Some(message)
    }

    fn retry_front(
        &self,
        deadline: Option<Deadline>,
        take: impl Fn(&mut Ring<T, N>) -> Option<T>,
    ) -> Option<T> {
        Self::retry(&self.not_empty, deadline, || {
            let mut ring = self.ring.lock();
            take(&mut ring).ok_or_else(|| self.not_empty.clear())
        })
        .ok()
    }

    /// Adds a message at the end. Waits while the queue is full.
    #[doc(alias = "SendLightMessageQueue")]
    pub fn send(&self, message: T) {
        let _ = self.put(message, None, Ring::push_back);
    }

    /// Adds a message at the end, or returns it if the queue is full.
    #[doc(alias = "TrySendLightMessageQueue")]
    pub fn try_send(&self, message: T) -> Result<(), T> {
        self.send_timeout(message, TimeSpan::ZERO)
    }

    /// Like [`Self::send`], and returns the message when the time is up.
    #[doc(alias = "TimedSendLightMessageQueue")]
    pub fn send_timeout(&self, message: T, timeout: TimeSpan) -> Result<(), T> {
        self.put(message, Some(Deadline::after(timeout)), Ring::push_back)
    }

    /// Adds a message before all others. Waits while the queue is full.
    #[doc(alias = "JamLightMessageQueue")]
    pub fn send_first(&self, message: T) {
        let _ = self.put(message, None, Ring::push_front);
    }

    /// Adds a message before all others, or returns it if the queue is full.
    #[doc(alias = "TryJamLightMessageQueue")]
    pub fn try_send_first(&self, message: T) -> Result<(), T> {
        self.send_first_timeout(message, TimeSpan::ZERO)
    }

    /// Like [`Self::send_first`], and returns the message when the time is up.
    #[doc(alias = "TimedJamLightMessageQueue")]
    pub fn send_first_timeout(&self, message: T, timeout: TimeSpan) -> Result<(), T> {
        self.put(message, Some(Deadline::after(timeout)), Ring::push_front)
    }

    /// Takes the first message. Waits while the queue is empty.
    #[doc(alias = "ReceiveLightMessageQueue")]
    pub fn receive(&self) -> T {
        self.get(None).expect("a wait without end")
    }

    /// Takes the first message if there is one.
    #[doc(alias = "TryReceiveLightMessageQueue")]
    pub fn try_receive(&self) -> Option<T> {
        self.receive_timeout(TimeSpan::ZERO)
    }

    /// Like [`Self::receive`], and returns `None` when the time is up.
    #[doc(alias = "TimedReceiveLightMessageQueue")]
    pub fn receive_timeout(&self, timeout: TimeSpan) -> Option<T> {
        self.get(Some(Deadline::after(timeout)))
    }

    /// Copies the first message without taking it. Waits while the queue is empty.
    #[doc(alias = "PeekLightMessageQueue")]
    pub fn peek(&self) -> T
    where
        T: Clone,
    {
        self.retry_front(None, |ring| ring.front().cloned())
            .expect("a wait without end")
    }

    /// Copies the first message if there is one.
    #[doc(alias = "TryPeekLightMessageQueue")]
    pub fn try_peek(&self) -> Option<T>
    where
        T: Clone,
    {
        self.peek_timeout(TimeSpan::ZERO)
    }

    /// Like [`Self::peek`], and returns `None` when the time is up.
    #[doc(alias = "TimedPeekLightMessageQueue")]
    pub fn peek_timeout(&self, timeout: TimeSpan) -> Option<T>
    where
        T: Clone,
    {
        let deadline = Deadline::after(timeout);
        self.retry_front(Some(deadline), |ring| ring.front().cloned())
    }
}

impl<T, const N: usize> Default for LightMessageQueue<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const N: usize> fmt::Debug for LightMessageQueue<T, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LightMessageQueue").finish_non_exhaustive()
    }
}
