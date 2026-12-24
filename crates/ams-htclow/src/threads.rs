// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The threads that wait for a computer and move the packets.

use ams_os::thread::{JoinHandle, system};
use ams_os::{expect_success, wait_any};
use ams_results::Result;
use ams_results::htclow::{CANCELLED, PROTOCOL_ERROR};
use bytemuck::{bytes_of, pod_read_unaligned};

use crate::control::Control;
use crate::driver::Driver;
use crate::manager::{Manager, State};
use crate::packet::{ControlHeader, HEADER_SIZE, PacketHeader};

impl Manager {
    #[doc(alias = "Listener")]
    pub(crate) fn start_listener(&'static self, driver: &'static dyn Driver) -> JoinHandle {
        self.cancel.clear();
        let options = system::HTC_HTCLOW_LISTEN.options();
        let thread = self
            .memory
            .listen_thread
            .spawn(&options, move || self.listen(driver));
        expect_success(thread)
    }

    fn listen(&'static self, driver: &'static dyn Driver) {
        while !self.cancel.try_wait() {
            if driver.connect(&self.cancel).is_err() {
                return;
            }
            expect_success(
                self.update(|state, signals| Control::on_driver_connected(&mut state.mux, signals)),
            );
            self.run_connection(driver);
            driver.shut_down();
            expect_success(
                self.update(|state, signals| {
                    Control::on_driver_disconnected(&mut state.mux, signals)
                }),
            );
        }
    }

    /// Sends and receives packets until one of the two fails.
    #[doc(alias = "Worker")]
    fn run_connection(&'static self, driver: &'static dyn Driver) {
        self.end.clear();
        let options = system::HTC_HTCLOW_SEND.options();
        let sender = self.memory.send_thread.spawn(&options, move || {
            // It ends in any case.
            let _ = self.send_packets(driver);
            self.end_connection(driver);
        });
        let sender = expect_success(sender);
        let _ = self.receive_packets(driver);
        self.end_connection(driver);
        sender.join();
    }

    fn end_connection(&self, driver: &dyn Driver) {
        self.end.signal();
        driver.cancel();
    }

    #[doc(alias = "ProcessReceive")]
    fn receive_packets(&self, driver: &dyn Driver) -> Result {
        let mut buffer = self.memory.receive_buffer.lock();
        loop {
            let mut header = [0; HEADER_SIZE];
            driver.receive(&mut header)?;
            // A packet that does not fit to the state is not the end of the connection, but one
            // with a bad header is.
            let control_header: ControlHeader = pod_read_unaligned(&header);
            if control_header.signature == ControlHeader::SIGNATURE {
                Control::check_header(&control_header)?;
                let body = &mut buffer[..control_header.body_size as usize];
                receive_body(driver, body)?;
                let _ = self.update(|State { control, mux }, signals| {
                    control.process_packet(mux, signals, &control_header, body)
                });
                continue;
            }
            let mut header: PacketHeader = pod_read_unaligned(&header);
            if header.signature != PacketHeader::SIGNATURE {
                return Err(PROTOCOL_ERROR);
            }
            self.lock().mux.check_header(&header)?;
            let body = &mut buffer[..header.body_size as usize];
            receive_body(driver, body)?;
            let mut rest = &*body;
            loop {
                self.signals.room.clear();
                let result =
                    self.update(|state, signals| state.mux.process_packet(signals, &header, rest));
                match result {
                    Ok(taken) if taken < rest.len() => {
                        header.offset = header.offset.wrapping_add(taken as u32);
                        rest = &rest[taken..];
                    }
                    _ => break,
                }
                self.wait_for_room()?;
            }
        }
    }

    /// Waits until a channel without flow control has been read. The computer has to wait too.
    fn wait_for_room(&self) -> Result {
        let mut holders = [
            (&self.signals.room).into(),
            (&self.end).into(),
            (&self.cancel).into(),
        ];
        match wait_any(&mut holders) {
            0 => Ok(()),
            _ => Err(CANCELLED),
        }
    }

    #[doc(alias = "ProcessSend")]
    fn send_packets(&self, driver: &dyn Driver) -> Result {
        let mut buffer = self.memory.send_buffer.lock();
        loop {
            let mut holders = [
                (&self.signals.control).into(),
                (&self.signals.data).into(),
                (&self.end).into(),
                (&self.cancel).into(),
            ];
            match wait_any(&mut holders) {
                0 => {
                    self.signals.control.clear();
                    while let Some(size) = self.take_control_packet(&mut *buffer) {
                        driver.send(&buffer[..size])?;
                    }
                }
                1 => {
                    self.signals.data.clear();
                    while let Some(header) = self.next_packet(&mut *buffer) {
                        driver.send(&buffer[..HEADER_SIZE + header.body_size as usize])?;
                        self.update(|state, signals| state.mux.remove_packet(signals, &header));
                    }
                }
                _ => return Err(CANCELLED),
            }
        }
    }

    /// Writes the next packet about the connection to `buffer` and returns its size.
    fn take_control_packet(&self, buffer: &mut [u8]) -> Option<usize> {
        let (header_bytes, body) = buffer.split_at_mut(HEADER_SIZE);
        let header = self.update(|State { control, mux }, signals| {
            let header = control.next_packet(body)?;
            Control::on_send(mux, signals, &header);
            Some(header)
        })?;
        header_bytes.copy_from_slice(bytes_of(&header));
        Some(HEADER_SIZE + header.body_size as usize)
    }

    /// Writes the next packet of a channel to `buffer`.
    fn next_packet(&self, buffer: &mut [u8]) -> Option<PacketHeader> {
        let (header_bytes, body) = buffer.split_at_mut(HEADER_SIZE);
        let header = self.lock().mux.next_packet(&self.signals, body)?;
        header_bytes.copy_from_slice(bytes_of(&header));
        Some(header)
    }
}

fn receive_body(driver: &dyn Driver, body: &mut [u8]) -> Result {
    if body.is_empty() {
        return Ok(());
    }
    driver.receive(body)
}
