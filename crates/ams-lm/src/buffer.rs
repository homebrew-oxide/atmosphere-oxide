// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::{fmt, mem};

use ams_os::{ConditionVariable, Mutex};

#[derive(Debug)]
struct State {
    /// The buffer that gets new data. The other one is for flushing.
    push_index: usize,
    sizes: [usize; 2],
    waiting_pushes: usize,
    is_push_canceled: bool,
    is_closed: bool,
}

/// Two buffers, so that programs can add data while a thread sends what was there before.
pub(crate) struct LogBuffer<const SIZE: usize> {
    state: Mutex<State>,
    buffers: [Mutex<[u8; SIZE]>; 2],
    /// Only one thread can flush.
    flush: Mutex<()>,
    push_ready: ConditionVariable,
    flush_ready: ConditionVariable,
}

impl<const SIZE: usize> LogBuffer<SIZE> {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                push_index: 0,
                sizes: [0; 2],
                waiting_pushes: 0,
                is_push_canceled: false,
                is_closed: false,
            }),
            buffers: [const { Mutex::new([0; SIZE]) }; 2],
            flush: Mutex::new(()),
            push_ready: ConditionVariable::new(),
            flush_ready: ConditionVariable::new(),
        }
    }

    /// Waits for room and adds the parts one after the other.
    ///
    /// Returns `false` if another thread called [`Self::cancel_pushes`], and for data that never
    /// has enough room.
    pub fn push(&self, parts: [&[u8]; 2]) -> bool {
        self.push_impl(parts, true)
    }

    /// Adds the parts one after the other if there is room.
    pub fn try_push(&self, parts: [&[u8]; 2]) -> bool {
        self.push_impl(parts, false)
    }

    fn push_impl(&self, parts: [&[u8]; 2], is_blocking: bool) -> bool {
        let size = parts[0].len() + parts[1].len();
        if size == 0 {
            return true;
        }
        if size > SIZE {
            return false;
        }

        let mut state = self.state.lock();
        while size > SIZE - state.sizes[state.push_index] {
            if !is_blocking {
                return false;
            }
            state.waiting_pushes += 1;
            self.push_ready.wait(&mut state);
            state.waiting_pushes -= 1;
            if state.is_push_canceled {
                state.is_push_canceled = state.waiting_pushes > 0;
                return false;
            }
        }

        let index = state.push_index;
        let start = state.sizes[index];
        // The flushing thread only has the other buffer.
        let mut buffer = self.buffers[index].lock();
        let target = &mut buffer[start..start + size];
        let (first, second) = target.split_at_mut(parts[0].len());
        first.copy_from_slice(parts[0]);
        second.copy_from_slice(parts[1]);
        state.sizes[index] += size;
        self.flush_ready.notify_one();
        true
    }

    /// Lets all threads return that wait for room.
    #[doc(alias = "CancelPush")]
    pub fn cancel_pushes(&self) {
        let mut state = self.state.lock();
        if state.waiting_pushes > 0 {
            state.is_push_canceled = true;
            self.push_ready.notify_all();
        }
    }

    /// Lets [`Self::flush`] return if there is no data.
    pub fn close(&self) {
        self.state.lock().is_closed = true;
        self.flush_ready.notify_all();
    }

    /// Waits for data and calls `send` with it.
    ///
    /// If `send` returns `false`, the data stays in the buffer for the next call.
    pub fn flush(&self, send: impl FnOnce(&mut [u8]) -> bool) -> bool {
        let _guard = self.flush.lock();
        let mut state = self.state.lock();
        if state.sizes[1 - state.push_index] == 0 {
            while state.sizes[state.push_index] == 0 {
                if state.is_closed {
                    return false;
                }
                self.flush_ready.wait(&mut state);
            }
            state.push_index = 1 - state.push_index;
            self.push_ready.notify_all();
        }
        let index = 1 - state.push_index;
        let size = state.sizes[index];
        drop(state);

        let is_sent = send(&mut self.buffers[index].lock()[..size]);
        if is_sent {
            self.state.lock().sizes[index] = 0;
        }
        is_sent
    }
}

impl<const SIZE: usize> fmt::Debug for LogBuffer<SIZE> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogBuffer").finish_non_exhaustive()
    }
}

/// The text for the client of `lm:get`.
#[doc(alias("CustomSinkBuffer", "LogGetterImpl"))]
#[derive(Debug)]
pub(crate) struct TextBuffer<const SIZE: usize> {
    buffer: [u8; SIZE],
    size: usize,
    dropped: u32,
}

impl<const SIZE: usize> TextBuffer<SIZE> {
    pub const fn new() -> Self {
        Self {
            buffer: [0; SIZE],
            size: 0,
            dropped: 0,
        }
    }

    /// Adds text, or counts it as dropped if there is no room for all of it.
    #[doc(alias = "TryPush")]
    pub fn push(&mut self, text: &[u8]) {
        match self.buffer[self.size..].get_mut(..text.len()) {
            Some(target) => {
                target.copy_from_slice(text);
                self.size += text.len();
            }
            None => self.dropped += 1,
        }
    }

    /// Removes the text, and returns it and how often text was dropped.
    ///
    /// The text after `max_size` bytes is lost, and counts as dropped once.
    #[doc(alias("TryFlush", "GetLog"))]
    pub fn take(&mut self, max_size: usize) -> (&[u8], u32) {
        if self.size == 0 {
            return (&[], 0);
        }
        let size = self.size.min(max_size);
        if size < self.size {
            self.dropped += 1;
        }
        self.size = 0;
        (&self.buffer[..size], mem::take(&mut self.dropped))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_data_that_was_not_sent() {
        let buffer = LogBuffer::<8>::new();
        assert!(buffer.try_push([b"ab", b"cd"]));
        assert!(buffer.try_push([b"", b""]));
        assert!(!buffer.flush(|data| {
            assert_eq!(data, b"abcd");
            data[0] = b'A';
            false
        }));

        // The other buffer takes new data now.
        assert!(buffer.try_push([b"01234567", b""]));
        assert!(!buffer.try_push([b"8", b""]));
        assert!(!buffer.push([b"01234567", b"8"]));
        assert!(buffer.flush(|data| data == b"Abcd"));
        assert!(!buffer.try_push([b"8", b""]));
        assert!(buffer.flush(|data| data == b"01234567"));
        assert!(buffer.try_push([b"8", b""]));
        buffer.close();
        assert!(buffer.flush(|data| data == b"8"));
        assert!(!buffer.flush(|_| unreachable!()));
    }

    #[test]
    fn counts_dropped_text() {
        let mut text = TextBuffer::<8>::new();
        text.push(b"123456");
        text.push(b"789");
        text.push(b"78");
        assert_eq!(text.take(8), (&b"12345678"[..], 1));
        assert_eq!(text.take(8), (&b""[..], 0));

        text.push(b"123456");
        assert_eq!(text.take(4), (&b"1234"[..], 1));
        assert_eq!(text.take(8), (&b""[..], 0));
    }
}
