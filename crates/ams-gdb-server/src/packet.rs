// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Packets with checksums, as GDB frames them.

use crate::text::{Text, hex_digit};
use crate::transport::{Session, Stream};

/// The most characters in a packet, in both directions.
#[doc(alias = "GdbPacketBufferSize")]
pub const MAX_PACKET_SIZE: usize = 0x7FFF;

/// What the debugger sends to stop the program, which is the character of Ctrl+C.
const BREAK: u8 = 3;

/// Room for a packet and what goes around it.
#[derive(Debug)]
pub struct Frame([u8; 1 + MAX_PACKET_SIZE + 3]);

impl Frame {
    pub const fn new() -> Self {
        Self([0; 1 + MAX_PACKET_SIZE + 3])
    }

    pub fn content(&mut self) -> Text<'_> {
        Text::new(&mut self.0[1..=MAX_PACKET_SIZE])
    }

    /// Completes a packet whose content has the given size.
    fn finish(&mut self, size: usize) -> &[u8] {
        let (content, end) = self.0[1..].split_at_mut(size);
        Text::new(&mut end[..3]).print(format_args!("#{:02x}", checksum(content)));
        self.0[0] = b'$';
        &self.0[..1 + size + 3]
    }
}

fn checksum(content: &[u8]) -> u8 {
    content.iter().fold(0, |sum, byte| sum.wrapping_add(*byte))
}

/// What came from the debugger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Received {
    /// A packet with this size.
    Packet(usize),
    /// A packet that was larger than [`MAX_PACKET_SIZE`].
    TooLarge,
    /// The program has to stop.
    Break,
    /// The data had no packet.
    Nothing,
}

/// What both sides agreed on.
#[derive(Debug)]
#[doc(alias = "GdbPacketIo")]
pub struct PacketMode {
    /// Whether packets are neither confirmed nor sent again.
    pub no_ack: bool,
}

impl PacketMode {
    /// Sends a packet until the debugger confirms it. Returns whether the debugger wants the
    /// program to stop instead.
    #[must_use]
    pub fn send<S: Stream>(&self, session: &Session<S>, frame: &mut Frame, size: usize) -> bool {
        let packet = frame.finish(size);
        'send: while session.send(packet).is_ok() && !self.no_ack {
            while let Some(byte) = session.next_byte() {
                match byte {
                    BREAK => return true,
                    b'+' => return false,
                    b'-' => continue 'send,
                    _ => {}
                }
            }
            break;
        }
        false
    }

    /// Receives a packet into the buffer. It does not wait for the start of one.
    pub fn receive<S: Stream>(
        &self,
        session: &Session<S>,
        buffer: &mut [u8; MAX_PACKET_SIZE],
    ) -> Received {
        self.try_receive(session, buffer)
            .unwrap_or(Received::Nothing)
    }

    /// Returns `None` after the end of the connection.
    fn try_receive<S: Stream>(
        &self,
        session: &Session<S>,
        buffer: &mut [u8; MAX_PACKET_SIZE],
    ) -> Option<Received> {
        loop {
            loop {
                if !session.has_input() {
                    return None;
                }
                match session.next_byte()? {
                    b'$' => break,
                    BREAK => return Some(Received::Break),
                    _ => {}
                }
            }

            let mut size = 0;
            let mut sum = 0_u8;
            loop {
                let byte = session.next_byte()?;
                if byte == b'#' {
                    break;
                }
                sum = sum.wrapping_add(byte);
                if let Some(place) = buffer.get_mut(size) {
                    *place = byte;
                }
                size += 1;
            }

            let digits = [session.next_byte()?, session.next_byte()?].map(hex_digit);
            let is_intact = match digits {
                [Some(high), Some(low)] => high << 4 | low == sum,
                _ => false,
            };
            if !self.no_ack {
                // The next byte tells if the connection is gone.
                let _ = session.send(if is_intact { b"+" } else { b"-" });
            }
            if is_intact || self.no_ack {
                return Some(match size {
                    ..=MAX_PACKET_SIZE => Received::Packet(size),
                    _ => Received::TooLarge,
                });
            }
        }
    }
}
