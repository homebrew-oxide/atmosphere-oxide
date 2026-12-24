// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use core::fmt;

use ams_fs::path::ENTRY_NAME_LENGTH_MAX;
use ams_host_socket::{HostConnection, HostSockets};
use ams_os::MessageQueue;
use ams_os::sync::Mutex;
use ams_os::thread::sleep;
use ams_results::Result;
use ams_util::TimeSpan;
use bytemuck::bytes_of_mut;

use crate::packet::RequestHeader;
use crate::processor::Processor;

/// The port that the program on the computer connects to.
#[doc(alias = "HtcsPortName")]
pub const PORT_NAME: &str = "iywys@$TioServer_FileServer";

/// How many threads answer requests.
#[doc(alias = "NumDispatchThreads")]
pub const DISPATCH_THREAD_COUNT: usize = 2;

/// The largest body of a request, and of an answer that is not a list. It has room for 1 MB of data.
#[doc(alias = "RequestBufferSize")]
pub const REQUEST_BUFFER_SIZE: usize =
    0x10_0000 + (0x40 + ENTRY_NAME_LENGTH_MAX).next_multiple_of(0x400);

const RETRY_INTERVAL: TimeSpan = TimeSpan::from_secs(1);

#[repr(C, align(16))]
struct Body([u8; REQUEST_BUFFER_SIZE]);

struct Request {
    header: RequestHeader,
    body: Body,
}

impl Request {
    /// Waits for a request, and returns whether there is one.
    fn receive(&mut self, connection: &dyn HostConnection) -> bool {
        if !connection.receive_exact(bytes_of_mut(&mut self.header)) {
            return false;
        }
        // Upstream has no limit here and writes over what comes after the buffer.
        match self.body.0.get_mut(..self.header.body_size as usize) {
            Some(body) => connection.receive_exact(body),
            None => false,
        }
    }
}

/// The memory for requests, which is a `static`.
pub struct RequestBuffers([Mutex<Request>; DISPATCH_THREAD_COUNT]);

impl RequestBuffers {
    #[expect(clippy::large_unopt_stack_frames, clippy::new_without_default)]
    pub const fn new() -> Self {
        Self(
            [const {
                Mutex::new(Request {
                    header: RequestHeader::EMPTY,
                    body: Body([0; _]),
                })
            }; _],
        )
    }
}

struct Work {
    request: &'static Mutex<Request>,
    connection: Arc<dyn HostConnection>,
}

/// The server, which usually is a `static`.
///
/// One thread is in [`run`](Self::run) and [`DISPATCH_THREAD_COUNT`] threads are in
/// [`dispatch`](Self::dispatch).
pub struct FileServer {
    buffers: &'static RequestBuffers,
    processor: Processor,
    free: MessageQueue<&'static Mutex<Request>, DISPATCH_THREAD_COUNT>,
    waiting: MessageQueue<Work, DISPATCH_THREAD_COUNT>,
}

impl FileServer {
    /// The function `mount` mounts the SD card with the name [`MOUNT_NAME`](crate::MOUNT_NAME).
    pub const fn new(buffers: &'static RequestBuffers, mount: fn() -> Result) -> Self {
        Self {
            buffers,
            processor: Processor::new(mount),
            free: MessageQueue::new(),
            waiting: MessageQueue::new(),
        }
    }

    /// Tells whether there is an SD card. Without one, all requests for files fail.
    #[doc(alias = "OnSdCardInsertionChanged")]
    pub fn set_inserted(&self, is_inserted: bool) {
        self.processor.set_inserted(is_inserted);
    }

    /// Takes requests from the computer, which has one connection at a time.
    pub fn run(&self, sockets: &dyn HostSockets) -> ! {
        for request in &self.buffers.0 {
            self.free.send(request);
        }
        loop {
            if let Some(listener) = sockets.bind(PORT_NAME) {
                while listener.listen() {
                    while let Some(connection) = listener.accept() {
                        self.serve(&connection);
                    }
                }
            }
            sleep(RETRY_INTERVAL);
        }
    }

    #[doc(alias = "OnFileServerHtcsSocketAccepted")]
    fn serve(&self, connection: &Arc<dyn HostConnection>) {
        loop {
            let request = self.free.receive();
            if !request.lock().receive(&**connection) {
                self.free.send(request);
                break;
            }
            self.waiting.send(Work {
                request,
                connection: connection.clone(),
            });
        }
        connection.shut_down();

        // A request that still runs could mount the SD card again.
        let requests = [(); DISPATCH_THREAD_COUNT].map(|()| self.free.receive());
        self.processor.unmount();
        for request in requests {
            self.free.send(request);
        }
    }

    /// Answers requests.
    #[doc(alias = "FileServerDispatchThreadFunction")]
    pub fn dispatch(&self) -> ! {
        loop {
            let Work {
                request,
                connection,
            } = self.waiting.receive();
            {
                let mut request = request.lock();
                let Request { header, body } = &mut *request;
                if !self.processor.process(header, &mut body.0, &*connection) {
                    connection.shut_down();
                }
            }
            drop(connection);
            self.free.send(request);
        }
    }
}

impl fmt::Debug for FileServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileServer").finish_non_exhaustive()
    }
}

impl fmt::Debug for RequestBuffers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestBuffers").finish_non_exhaustive()
    }
}
