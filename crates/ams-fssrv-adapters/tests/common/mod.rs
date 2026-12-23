// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A file system in memory, and a server for it.

#![allow(dead_code)]

mod tree;

use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_sf::ServerManager;

pub use tree::Tree;

/// Makes a value live forever, like a static.
pub fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

pub type Server = ServerManager<1, 32, 0x1000, 4, 64>;

/// A server with a thread, which ends together with this value.
pub struct RunningServer {
    pub manager: &'static Server,
    thread: Option<JoinHandle>,
}

impl RunningServer {
    pub fn start() -> Self {
        let manager = shared(Server::new());
        let storage = shared(ThreadStorage::<0x10000>::new());
        let options = ThreadOptions::new("server", 16);
        let thread = storage.spawn(&options, || manager.run()).unwrap();
        Self {
            manager,
            thread: Some(thread),
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.manager.request_stop();
        self.thread.take().unwrap().join();
    }
}
