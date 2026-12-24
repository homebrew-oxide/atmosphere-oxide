// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Requests and answers over the channels.

use ams_htclow::{Buffers, Channel, ChannelConfig, ChannelKey, Manager, ModuleId, ReceiveOption};
use ams_results::htcfs::{
    HTCLOW_CHANNEL_CLOSED, UNEXPECTED_RESPONSE_BODY_SIZE, UNEXPECTED_RESPONSE_PACKET_CATEGORY,
    UNEXPECTED_RESPONSE_PACKET_TYPE, UNEXPECTED_RESPONSE_PROTOCOL_ID,
    UNEXPECTED_RESPONSE_PROTOCOL_VERSION, UNSUPPORTED_PROTOCOL_VERSION,
};
use ams_results::{Error, Result};
use bytemuck::Zeroable;

use crate::protocol::{
    Header, MAX_BODY_SIZE, MAX_VERSION, PROTOCOL, READY, category, check_status, kind,
};

#[doc(alias = "RpcChannelId")]
pub(crate) const RPC_CHANNEL: ChannelKey = ChannelKey::new(ModuleId::HTCFS, 0);

/// The channel for data that is too large for a packet.
#[doc(alias = "DataChannelId")]
const DATA_CHANNEL: ChannelKey = ChannelKey::new(ModuleId::HTCFS, 1);

/// The channel as a parameter of a request.
pub(crate) const DATA_CHANNEL_PARAM: i64 = DATA_CHANNEL.channel as i64;

/// Requests that are smaller go into one packet.
pub(crate) const PACKET_SIZE: usize = 0xE020;

/// Takes data at an offset.
pub(crate) type Sink<'a> = &'a mut dyn FnMut(usize, &[u8]);

/// Fills memory with the data at an offset.
pub(crate) type Source<'a> = &'a mut dyn FnMut(usize, &mut [u8]);

/// A request for elements that come over the other channel.
#[derive(Debug)]
pub(crate) struct LargeRead<'a> {
    pub kind: u16,
    pub params: &'a [i64],
    pub element_size: usize,
    pub max_count: usize,
    /// The error for more elements than that.
    pub bad_count: Error,
}

/// The connection to the computer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Connection {
    channel: Channel<'static>,
    version: i16,
}

impl Connection {
    /// Agrees on a version with the computer.
    #[doc(alias = "SetUpProtocol")]
    pub fn set_up(channel: Channel<'static>, packet: &mut [u8; PACKET_SIZE]) -> Result<Self> {
        let mut connection = Self {
            channel,
            version: 0,
        };
        let mut session = Session { connection, packet };
        let answer = session.negotiate(kind::GET_MAX_PROTOCOL_VERSION, 0)?;
        let max_version = answer.params[1] as i16;
        if max_version < 0 {
            return Err(UNSUPPORTED_PROTOCOL_VERSION);
        }
        let version = max_version.min(MAX_VERSION);
        session.negotiate(kind::SET_PROTOCOL_VERSION, version)?;
        connection.version = version;
        Ok(connection)
    }
}

/// The connection, for one thread at a time.
#[derive(Debug)]
pub(crate) struct Session<'a> {
    pub connection: Connection,
    pub packet: &'a mut [u8; PACKET_SIZE],
}

impl Session<'_> {
    /// Does a request about the version, which does not have to be the same in the answer.
    fn negotiate(&mut self, kind: u16, version: i16) -> Result<Header> {
        self.send_request(kind, &[version.into()], 0, |_| {})?;
        let (answer, _) = self.receive_answer(kind, false)?;
        answer.check_status()?;
        Ok(answer)
    }

    /// Does a request with a body for an answer that may have one too.
    ///
    /// The body of the answer is in the packet then, and its size comes with the header.
    pub fn request(
        &mut self,
        kind: u16,
        params: &[i64],
        body_size: usize,
        write: impl FnOnce(&mut [u8]),
    ) -> Result<(Header, usize)> {
        self.send_request(kind, params, body_size, write)?;
        self.receive_answer(kind, true)
    }

    /// Does a request for an answer without a body.
    pub fn call(&mut self, kind: u16, params: &[i64], body: &[u8]) -> Result<Header> {
        self.call_with(kind, params, body.len(), |out| out.copy_from_slice(body))
    }

    /// Like [`Self::call`], with a function that writes the body.
    pub fn call_with(
        &mut self,
        kind: u16,
        params: &[i64],
        body_size: usize,
        write: impl FnOnce(&mut [u8]),
    ) -> Result<Header> {
        let (answer, size) = self.request(kind, params, body_size, write)?;
        check_empty(size)?;
        answer.check()?;
        Ok(answer)
    }

    /// Does a request that cannot fail on the computer.
    pub fn call_without_result(&mut self, kind: u16, params: &[i64]) -> Result<Header> {
        let (answer, size) = self.request(kind, params, 0, |_| {})?;
        check_empty(size)?;
        answer.check_status()?;
        Ok(answer)
    }

    /// Like [`Self::request`], for answers that only have a body if there is no error.
    ///
    /// `check` finds out whether there is one.
    pub fn read(
        &mut self,
        kind: u16,
        params: &[i64],
        body: &[u8],
        check: impl FnOnce(&Header) -> Result,
    ) -> Result<(Header, usize)> {
        let (answer, size) =
            self.request(kind, params, body.len(), |out| out.copy_from_slice(body))?;
        if let Err(error) = check(&answer) {
            check_empty(size)?;
            return Err(error);
        }
        Ok((answer, size))
    }

    /// Reads elements over the other channel, and returns how many there are.
    ///
    /// The computer can send the data before the answer, so this takes what comes first.
    #[doc(alias = "ReadFileLarge")]
    #[doc(alias = "ReadDirectoryLarge")]
    pub fn read_large(
        &mut self,
        manager: &'static Manager,
        memory: &mut Option<&'static mut [u8]>,
        read: &LargeRead<'_>,
        sink: Sink<'_>,
    ) -> Result<usize> {
        let max_size = read.max_count * read.element_size;
        with_data_channel(manager, memory, true, |data| {
            self.send_request(read.kind, read.params, 0, |_| {})?;
            let own = self.connection.channel;
            let mut offset = 0;
            let mut early = Ok(0);
            while early.is_ok() && own.wait_receive_or(Header::SIZE, &data) == Ok(false) {
                early = self.receive_data(data, offset, max_size, sink);
                offset += early.unwrap_or(0);
            }
            // The answer comes also if there is something wrong with the data.
            let (answer, body_size) = self.receive_answer(read.kind, true)?;
            check_empty(body_size)?;
            answer.check()?;
            early?;

            let count = usize::try_from(answer.params[2])
                .ok()
                .filter(|count| *count <= read.max_count)
                .ok_or(read.bad_count)?;
            let size = count * read.element_size;
            while offset < size {
                offset += self.receive_data(data, offset, size, sink)?;
            }
            match offset == size {
                true => Ok(count),
                false => Err(read.bad_count),
            }
        })
    }

    /// Takes the next part of data that ends at `size`.
    fn receive_data(
        &mut self,
        data: Channel<'_>,
        offset: usize,
        size: usize,
        sink: Sink<'_>,
    ) -> Result<usize> {
        let room = PACKET_SIZE.min(size - offset);
        if room == 0 {
            return Err(UNEXPECTED_RESPONSE_BODY_SIZE);
        }
        let received = data
            .receive(&mut self.packet[..room], ReceiveOption::Any)
            .map_err(|_| HTCLOW_CHANNEL_CLOSED)?;
        sink(offset, &self.packet[..received]);
        Ok(received)
    }

    /// Writes data over the other channel when the computer is ready.
    pub fn write_large(
        &mut self,
        manager: &'static Manager,
        memory: &mut Option<&'static mut [u8]>,
        params: [i64; 3],
        size: usize,
        source: Source<'_>,
    ) -> Result {
        let kind = kind::WRITE_FILE_LARGE;
        let [handle, option, offset] = params;
        let params = [handle, option, offset, size as i64, DATA_CHANNEL_PARAM];
        let (answer, body_size) = self.request(kind, &params, 0, |_| {})?;
        check_empty(body_size)?;
        if answer.params[0] != READY {
            return check_status(answer.params[0]);
        }
        let sent = with_data_channel(manager, memory, false, |data| {
            let mut offset = 0;
            while offset < size {
                let part = &mut self.packet[..PACKET_SIZE.min(size - offset)];
                source(offset, part);
                send_all(data, part)?;
                offset += part.len();
            }
            data.flush().map_err(|_| HTCLOW_CHANNEL_CLOSED)
        });
        // The answer comes also if the computer did not want the data.
        let (answer, body_size) = self.receive_answer(kind, true)?;
        check_empty(body_size)?;
        answer.check()?;
        sent
    }

    fn send_request(
        &mut self,
        kind: u16,
        params: &[i64],
        body_size: usize,
        write: impl FnOnce(&mut [u8]),
    ) -> Result {
        let Connection { channel, version } = self.connection;
        let header = Header::request(version, kind, body_size, params);
        let header = bytemuck::bytes_of(&header);
        let mut start = Header::SIZE;
        if start + body_size < PACKET_SIZE {
            self.packet[..start].copy_from_slice(header);
        } else {
            send_all(channel, header)?;
            start = 0;
        }
        write(&mut self.packet[start..start + body_size]);
        send_all(channel, &self.packet[..start + body_size])?;
        channel.flush().map_err(|_| HTCLOW_CHANNEL_CLOSED)
    }

    /// Receives an answer with its body, so that the next one starts behind it.
    #[doc(alias = "CheckResponseHeader")]
    fn receive_answer(&mut self, kind: u16, checks_version: bool) -> Result<(Header, usize)> {
        let Connection { channel, version } = self.connection;
        let mut header = Header::zeroed();
        receive_all(channel, bytemuck::bytes_of_mut(&mut header))?;
        let body_size = usize::try_from(header.body_size).unwrap_or(usize::MAX);
        let error = if header.protocol != PROTOCOL {
            UNEXPECTED_RESPONSE_PROTOCOL_ID
        } else if header.category != category::RESPONSE {
            UNEXPECTED_RESPONSE_PACKET_CATEGORY
        } else if header.kind != kind {
            UNEXPECTED_RESPONSE_PACKET_TYPE
        } else if checks_version && header.version != version {
            UNEXPECTED_RESPONSE_PROTOCOL_VERSION
        } else if body_size > MAX_BODY_SIZE {
            UNEXPECTED_RESPONSE_BODY_SIZE
        } else {
            receive_all(channel, &mut self.packet[..body_size])?;
            return Ok((header, body_size));
        };
        // Nobody knows where the next answer starts.
        channel.shut_down();
        Err(error)
    }
}

fn check_empty(body_size: usize) -> Result {
    match body_size {
        0 => Ok(()),
        _ => Err(UNEXPECTED_RESPONSE_BODY_SIZE),
    }
}

fn send_all(channel: Channel<'_>, data: &[u8]) -> Result {
    match channel.send(data) {
        Ok(size) if size == data.len() => Ok(()),
        _ => Err(HTCLOW_CHANNEL_CLOSED),
    }
}

fn receive_all(channel: Channel<'_>, data: &mut [u8]) -> Result {
    if data.is_empty() {
        return Ok(());
    }
    match channel.receive(data, ReceiveOption::All) {
        Ok(size) if size == data.len() => Ok(()),
        _ => Err(HTCLOW_CHANNEL_CLOSED),
    }
}

/// Opens and connects the other channel for `f`.
fn with_data_channel<R>(
    manager: &'static Manager,
    memory: &mut Option<&'static mut [u8]>,
    is_receiver: bool,
    f: impl FnOnce(Channel<'_>) -> Result<R>,
) -> Result<R> {
    let own = memory.take().expect("only this function takes it");
    let (receive, send) = match is_receiver {
        true => (own, &mut [][..]),
        false => (&mut [][..], own),
    };
    let (result, buffers) =
        match manager.open(DATA_CHANNEL, ChannelConfig::BULK, Buffers { receive, send }) {
            Ok(channel) => {
                let result = match channel.connect() {
                    Ok(()) => f(channel),
                    Err(_) => Err(HTCLOW_CHANNEL_CLOSED),
                };
                let buffers = channel.close().expect("only this function closes it");
                (result, buffers)
            }
            Err(error) => (Err(error.error), error.buffers),
        };
    *memory = Some(match is_receiver {
        true => buffers.receive,
        false => buffers.send,
    });
    result
}
