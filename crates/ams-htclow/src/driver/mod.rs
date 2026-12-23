// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What moves the packets to the computer and back.

mod discovery;
mod socket;
mod usb;

use ams_os::Event;
use ams_results::Result;

pub use socket::{SOCKET_CONFIG, SOCKET_MEMORY_SIZE, SocketDriver};
pub use usb::{UsbDriver, UsbMemory};

use crate::control::DeviceInfo;
use crate::types::DriverType;

/// Moves bytes between the console and one computer.
///
/// One thread connects and receives, and another one sends.
#[doc(alias = "IDriver")]
pub trait Driver: Sync {
    fn driver_type(&self) -> DriverType;

    /// Gets ready for [`connect`](Self::connect). The computer may see the description of the
    /// console before it connects.
    fn open(&'static self, device: &DeviceInfo) -> Result;

    fn close(&self);

    /// Waits for a computer. Fails if `cancel` is signaled, which [`cancel`](Self::cancel) follows.
    fn connect(&self, cancel: &Event) -> Result;

    /// Ends the connection.
    fn shut_down(&self);

    /// Sends all of `data`.
    fn send(&self, data: &[u8]) -> Result;

    /// Waits until `data` is full.
    fn receive(&self, data: &mut [u8]) -> Result;

    /// Lets the current and all later calls of [`send`](Self::send) and [`receive`](Self::receive)
    /// fail until the next connection. It also lets [`connect`](Self::connect) look at its event.
    #[doc(alias = "CancelSendReceive")]
    fn cancel(&self);

    /// The console falls asleep. There is no connection.
    fn suspend(&self);

    /// The console is awake again.
    fn resume(&'static self, device: &DeviceInfo);
}
