// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Connections to a debugger, and the bytes that arrive on them.

use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use ams_os::thread::{HIGHEST_PRIORITY, JoinHandle, ThreadOptions, ThreadStorage};
use ams_os::{ConditionVariable, Mutex, RwLock, expect_success};

/// The connection is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Disconnected;

/// A way for debuggers to reach the server.
pub trait Transport {
    type Listener: Listener<Stream = Self::Stream>;
    type Stream: Stream;

    /// Creates a socket and gives it the address of the server.
    fn bind(&self) -> Result<Self::Listener, Disconnected>;
}

pub trait Listener {
    type Stream: Stream;

    fn listen(&self) -> Result<(), Disconnected>;

    /// Waits for the next debugger.
    fn accept(&self) -> Result<Self::Stream, Disconnected>;
}

/// A connection, which several threads use. It closes when it is dropped.
pub trait Stream: Send + Sync + 'static {
    /// Waits for data and returns its size, which is not zero.
    fn receive(&self, data: &mut [u8]) -> Result<usize, Disconnected>;

    /// Sends all of the data.
    fn send(&self, data: &[u8]) -> Result<(), Disconnected>;

    /// Ends the connection, also for threads that wait in [`Self::receive`].
    fn shut_down(&self);
}

const RECEIVE_BUFFER_SIZE: usize = 0x1000;

/// Data that arrived.
#[doc(alias = "TransportReceiveBuffer")]
struct Input {
    data: [u8; RECEIVE_BUFFER_SIZE],
    start: usize,
    end: usize,
    is_open: bool,
}

/// A connection with a thread that receives, so that others can wait for data and send at the same
/// time.
#[doc(alias = "TransportSession")]
pub struct Session<S> {
    stream: RwLock<Option<S>>,
    input: Mutex<Input>,
    /// The input got data, became empty, or closed.
    changed: ConditionVariable,
    is_valid: AtomicBool,
    receive_thread: ThreadStorage<0x3000>,
}

impl<S> fmt::Debug for Session<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("is_valid", &self.is_valid)
            .finish_non_exhaustive()
    }
}

impl<S: Stream> Session<S> {
    pub const fn new() -> Self {
        Self {
            stream: RwLock::new(None),
            input: Mutex::new(Input {
                data: [0; RECEIVE_BUFFER_SIZE],
                start: 0,
                end: 0,
                is_open: false,
            }),
            changed: ConditionVariable::new(),
            is_valid: AtomicBool::new(false),
            receive_thread: ThreadStorage::new(),
        }
    }

    /// Starts to receive. The returned thread is for [`Self::close`].
    pub fn open(&'static self, stream: S) -> JoinHandle {
        *self.stream.write() = Some(stream);
        {
            let mut input = self.input.lock();
            (input.start, input.end, input.is_open) = (0, 0, true);
        }
        self.is_valid.store(true, Relaxed);
        let options = ThreadOptions::new("dmnt.Receive", HIGHEST_PRIORITY - 1);
        expect_success(self.receive_thread.spawn(&options, || self.receive()))
    }

    pub fn close(&self, receive_thread: JoinHandle) {
        self.invalidate();
        if let Some(stream) = &*self.stream.read() {
            stream.shut_down();
        }
        receive_thread.join();
        *self.stream.write() = None;
    }

    pub fn is_valid(&self) -> bool {
        self.is_valid.load(Relaxed)
    }

    fn invalidate(&self) {
        self.is_valid.store(false, Relaxed);
        self.input.lock().is_open = false;
        self.changed.notify_all();
    }

    #[doc(alias = "ReceiveThreadFunction")]
    fn receive(&self) {
        let mut data = [0; RECEIVE_BUFFER_SIZE];
        let stream = self.stream.read();
        while let Some(Ok(size)) = stream.as_ref().map(|stream| stream.receive(&mut data)) {
            let mut input = self.input.lock();
            self.changed.wait_while(&mut input, |input| {
                input.is_open && input.start != input.end
            });
            if !input.is_open {
                break;
            }
            input.data[..size].copy_from_slice(&data[..size]);
            (input.start, input.end) = (0, size);
            self.changed.notify_all();
        }
        self.invalidate();
    }

    /// Returns whether there is data at the moment.
    pub fn has_input(&self) -> bool {
        let input = self.input.lock();
        input.start != input.end
    }

    /// Waits for data. Returns false after the end of the connection.
    #[doc(alias = "WaitToBeReadable")]
    pub fn wait_for_input(&self) -> bool {
        let mut input = self.input.lock();
        self.changed.wait_while(&mut input, |input| {
            input.is_open && input.start == input.end
        });
        input.start != input.end
    }

    /// Waits for the next byte. Returns `None` after the end of the connection.
    #[doc(alias = "GetChar")]
    pub fn next_byte(&self) -> Option<u8> {
        let mut input = self.input.lock();
        self.changed.wait_while(&mut input, |input| {
            input.is_open && input.start == input.end
        });
        if input.start == input.end {
            return None;
        }
        let byte = input.data[input.start];
        input.start += 1;
        if input.start == input.end {
            self.changed.notify_all();
        }
        Some(byte)
    }

    #[doc(alias = "PutString")]
    pub fn send(&self, data: &[u8]) -> Result<(), Disconnected> {
        let stream = self.stream.read();
        let result = stream.as_ref().ok_or(Disconnected)?.send(data);
        if result.is_err() {
            self.invalidate();
        }
        result
    }
}
