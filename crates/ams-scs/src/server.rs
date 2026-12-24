// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use core::fmt;

use ams_host_socket::{HostConnection, HostListener, HostSockets};
use ams_os::sync::Mutex;
use ams_os::{ClearMode, Event};
use ams_util::{KIB, TimeSpan};
use bytemuck::{Zeroable, bytes_of_mut};

use crate::{CommandHeader, CommandProcessor, Shell};

const BUFFER_SIZE: usize = 64 * KIB;

/// Reads commands from the connections with one port, one after the other.
///
/// It has a large buffer, so it should be a `static`.
pub struct ShellServer {
    port: &'static str,
    /// The body of a command.
    buffer: Mutex<[u8; BUFFER_SIZE]>,
    stop: Event,
    listener: Mutex<Option<Arc<dyn HostListener>>>,
    connection: Mutex<Option<Arc<dyn HostConnection>>>,
}

impl ShellServer {
    #[doc(alias = "Initialize")]
    pub const fn new(port: &'static str) -> Self {
        Self {
            port,
            buffer: Mutex::new([0; BUFFER_SIZE]),
            stop: Event::new(false, ClearMode::Manual),
            listener: Mutex::new(None),
            connection: Mutex::new(None),
        }
    }

    /// Handles commands until [`Self::stop`].
    #[doc(alias("Start", "DoShellServer"))]
    pub fn run(&self, sockets: &dyn HostSockets, shell: &Shell, processor: &dyn CommandProcessor) {
        while !self.stop.try_wait() {
            if let Some(listener) = sockets.bind(self.port) {
                *self.listener.lock() = Some(listener.clone());
                self.accept(&*listener, shell, processor);
                *self.listener.lock() = None;
            }
            // The computer or the service for its sockets is not there yet.
            self.stop.wait_timeout(TimeSpan::from_millis(100));
        }
    }

    fn accept(&self, listener: &dyn HostListener, shell: &Shell, processor: &dyn CommandProcessor) {
        while !self.stop.try_wait() && listener.listen() {
            let Some(connection) = listener.accept() else {
                continue;
            };
            *self.connection.lock() = Some(connection.clone());
            if !self.stop.try_wait() {
                self.serve(&connection, shell, processor);
            }
            *self.connection.lock() = None;
            shell.unsubscribe(&connection);
        }
    }

    fn serve(
        &self,
        connection: &Arc<dyn HostConnection>,
        shell: &Shell,
        processor: &dyn CommandProcessor,
    ) {
        let mut buffer = self.buffer.lock();
        while let Some(header) = receive_command(&**connection, &mut *buffer) {
            let body = &buffer[..header.body_size as usize];
            if !processor.process_command(shell, &header, body, connection) {
                return;
            }
        }
    }

    /// Lets [`Self::run`] return. It cannot start again.
    pub fn stop(&self) {
        self.stop.signal();
        if let Some(connection) = &*self.connection.lock() {
            connection.shut_down();
        }
        if let Some(listener) = &*self.listener.lock() {
            listener.close();
        }
    }
}

/// Receives a command and copies its body to the start of the buffer.
fn receive_command(connection: &dyn HostConnection, buffer: &mut [u8]) -> Option<CommandHeader> {
    let mut header = CommandHeader::zeroed();
    if !connection.receive_exact(bytes_of_mut(&mut header)) {
        return None;
    }
    let size = header.body_size as usize;
    // Upstream also needs one byte more than the body.
    let is_complete = size < buffer.len() && connection.receive_exact(&mut buffer[..size]);
    is_complete.then_some(header)
}

impl fmt::Debug for ShellServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShellServer")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}
