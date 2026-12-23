// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

#![allow(dead_code)]

use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_util::TimeSpan;

pub const fn ms(milliseconds: i64) -> TimeSpan {
    TimeSpan::from_millis(milliseconds)
}

/// Makes a value live forever, like a static.
pub fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// Runs a thread. The main thread has the priority 16.
pub fn spawn(name: &str, priority: i32, main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage = shared(ThreadStorage::<0x1000>::new());
    let options = ThreadOptions::new(name, priority);
    storage.spawn(&options, main).unwrap()
}

/// What happened, in order.
pub struct Log(std::sync::Mutex<Vec<&'static str>>);

impl Log {
    pub const fn new() -> Self {
        Self(std::sync::Mutex::new(Vec::new()))
    }

    pub fn add(&self, entry: &'static str) {
        self.0.lock().unwrap().push(entry);
    }

    pub fn take(&self) -> Vec<&'static str> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

pub fn join_all(threads: impl IntoIterator<Item = JoinHandle>) {
    threads.into_iter().for_each(JoinHandle::join);
}
