// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use ams_htclow::{ChannelKey, Manager};

use crate::host::{DATA, ERROR, Host, MAX_DATA, Packet, connect_services};

/// The computer lets the console send as much as it wants.
const SHARE: u64 = u64::MAX / 2;

const MAX_PACKET_SIZE: usize = 0xE000;

#[derive(Debug, Default)]
struct Stream {
    received: Vec<u8>,
    received_offset: u32,
    sent: u64,
    /// How much the console has room for.
    share: u64,
}

/// A packet of the calls between the console and the computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rpc {
    pub protocol: i16,
    pub version: i16,
    pub category: i16,
    pub kind: u16,
    pub task_id: u32,
    pub params: [i64; 5],
    pub body: Vec<u8>,
}

impl Rpc {
    pub const REQUEST: i16 = 0;
    pub const RESPONSE: i16 = 1;
    pub const NOTIFICATION: i16 = 2;

    /// Makes the answer for a request.
    pub fn answer(&self, params: &[i64], body: &[u8]) -> Self {
        let mut all = [0; 5];
        all[..params.len()].copy_from_slice(params);
        Self {
            category: Self::RESPONSE,
            params: all,
            body: body.into(),
            ..self.clone()
        }
    }

    pub fn notification(&self) -> Self {
        Self {
            category: Self::NOTIFICATION,
            ..self.answer(&[], &[])
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(self.protocol.to_le_bytes());
        bytes.extend(self.version.to_le_bytes());
        bytes.extend(self.category.to_le_bytes());
        bytes.extend(self.kind.to_le_bytes());
        bytes.extend((self.body.len() as i64).to_le_bytes());
        bytes.extend(self.task_id.to_le_bytes());
        bytes.extend([0; 4]);
        bytes.extend(self.params.iter().flat_map(|param| param.to_le_bytes()));
        bytes.extend(&self.body);
        bytes
    }
}

/// The programs on a computer that is connected to the console.
///
/// Only one thread of a test uses it. The console has to answer while a method runs.
#[derive(Debug)]
pub struct Computer {
    host: &'static Host,
    streams: HashMap<ChannelKey, Stream>,
    /// Channels that the console has ended because of an error.
    errors: Vec<ChannelKey>,
}

impl Computer {
    /// Plugs in and does the handshake.
    ///
    /// This needs all service channels. The ones in `others` are not part of the test.
    pub fn connect(manager: &'static Manager, host: &'static Host, others: &[ChannelKey]) -> Self {
        for key in others {
            manager.channel(*key).close();
        }
        host.start();
        let threads = connect_services(manager, others);
        host.ready();
        for thread in threads {
            thread.join();
        }
        Self {
            host,
            streams: HashMap::new(),
            errors: Vec::new(),
        }
    }

    pub const fn host(&self) -> &'static Host {
        self.host
    }

    /// Pulls the cable out.
    pub fn disconnect(self) {
        self.host.plug(false);
    }

    fn handle(&mut self, packet: Packet) {
        assert!(!packet.is_control, "{packet:?}");
        let host = self.host;
        let stream = match self.streams.entry(packet.channel) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                if packet.kind == MAX_DATA {
                    host.max_data(packet.channel, SHARE);
                }
                entry.insert(Stream::default())
            }
        };
        match packet.kind {
            DATA => {
                assert_eq!(
                    packet.offset, stream.received_offset,
                    "{:?}",
                    packet.channel
                );
                stream.received_offset = packet.offset.wrapping_add(packet.body.len() as u32);
                stream.received.extend(packet.body);
                stream.share = stream.share.max(packet.share);
            }
            MAX_DATA => stream.share = stream.share.max(packet.share),
            ERROR => self.errors.push(packet.channel),
            kind => panic!("unknown packet {kind}"),
        }
    }

    /// Forgets a channel, so that the console can open it again.
    pub fn forget(&mut self, key: ChannelKey) {
        self.streams.remove(&key);
    }

    /// Handles what the console has sent so far.
    pub fn poll(&mut self) {
        while let Some(packet) = self.host.try_next() {
            self.handle(packet);
        }
    }

    /// Returns the channels that the console has refused since the last call.
    pub fn take_errors(&mut self) -> Vec<ChannelKey> {
        std::mem::take(&mut self.errors)
    }

    /// Waits for data from the console.
    pub fn read(&mut self, key: ChannelKey, size: usize) -> Vec<u8> {
        loop {
            if let Some(stream) = self.streams.get_mut(&key)
                && stream.received.len() >= size
            {
                return stream.received.drain(..size).collect();
            }
            let packet = self.host.next();
            self.handle(packet);
        }
    }

    /// Sends data over a channel with flow control.
    pub fn write(&mut self, key: ChannelKey, data: &[u8]) {
        for chunk in data.chunks(MAX_PACKET_SIZE) {
            let mut rest = chunk;
            while !rest.is_empty() {
                let stream = self.streams.entry(key).or_default();
                let room = (stream.share - stream.sent).min(rest.len() as u64) as usize;
                if room == 0 {
                    let packet = self.host.next();
                    self.handle(packet);
                    continue;
                }
                let (now, later) = rest.split_at(room);
                self.host.data(key, stream.sent as u32, SHARE, now);
                stream.sent += now.len() as u64;
                rest = later;
            }
        }
    }

    /// Sends data over a channel without flow control.
    pub fn write_bulk(&mut self, key: ChannelKey, data: &[u8]) {
        let stream = self.streams.entry(key).or_default();
        for chunk in data.chunks(MAX_PACKET_SIZE) {
            self.host.data(key, stream.sent as u32, 0, chunk);
            stream.sent += chunk.len() as u64;
        }
    }

    /// Refuses a channel.
    pub fn refuse(&mut self, key: ChannelKey) {
        self.host.packet(ERROR, 5, key, 0, 0, &[]);
    }

    /// Waits for a call of the console.
    pub fn next_call(&mut self, key: ChannelKey) -> Rpc {
        let header = self.read(key, 0x40);
        let i16_at = |at: usize| i16::from_le_bytes(header[at..][..2].try_into().unwrap());
        let i64_at = |at: usize| i64::from_le_bytes(header[at..][..8].try_into().unwrap());
        Rpc {
            protocol: i16_at(0),
            version: i16_at(2),
            category: i16_at(4),
            kind: i16_at(6) as u16,
            task_id: i64_at(0x10) as u32,
            params: std::array::from_fn(|index| i64_at(0x18 + 8 * index)),
            body: self.read(key, i64_at(8) as usize),
        }
    }

    pub fn send(&mut self, key: ChannelKey, packet: &Rpc) {
        self.write(key, &packet.to_bytes());
    }

    /// Waits for a call and answers it.
    pub fn answer(&mut self, key: ChannelKey, params: &[i64], body: &[u8]) -> Rpc {
        let call = self.next_call(key);
        assert_eq!(call.category, Rpc::REQUEST);
        self.send(key, &call.answer(params, body));
        call
    }
}
