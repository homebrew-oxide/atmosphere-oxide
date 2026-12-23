// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What moves the packets to the computer and back.

use ams_os::Event;
use ams_results::Result;

use crate::types::DriverType;

/// Moves bytes between the console and one computer.
///
/// One thread connects and receives, and another one sends.
#[doc(alias = "IDriver")]
pub trait Driver: Sync {
    fn driver_type(&self) -> DriverType;

    /// Gets ready for [`connect`](Self::connect).
    fn open(&self) -> Result;

    fn close(&self);

    /// Waits for a computer. Fails when `cancel` is signaled.
    fn connect(&self, cancel: &Event) -> Result;

    /// Ends the connection.
    fn shut_down(&self);

    /// Sends all of `data`.
    fn send(&self, data: &[u8]) -> Result;

    /// Waits until `data` is full.
    fn receive(&self, data: &mut [u8]) -> Result;

    /// Lets the current and all later calls of [`send`](Self::send) and [`receive`](Self::receive)
    /// fail until the next connection.
    fn cancel_send_receive(&self);

    /// The console falls asleep. There is no connection.
    fn suspend(&self);

    /// The console is awake again.
    fn resume(&self);
}
