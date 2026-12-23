// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Containers and data sets on top of bulk transfers.

use alloc::vec::Vec;

use crate::ptp::{
    ContainerType, ResponseCode, STRING_MAX_LENGTH, USB_BULK_HEADER_LENGTH,
    USB_BULK_HIGH_SPEED_MAX_PACKET_LENGTH,
};
use crate::{Error, Result};

/// The two bulk endpoints.
///
/// Both buffers have the same size, which does not change. A transfer from the computer that is
/// shorter than the buffer ends what the computer sends.
pub trait Transport {
    /// Waits for one bulk transfer and returns its length.
    fn receive(&mut self) -> Result<usize>;

    /// The buffer that [`receive`](Self::receive) fills.
    fn received(&self) -> &[u8];

    fn send_buffer(&mut self) -> &mut [u8];

    /// Sends the start of the send buffer as one bulk transfer. A length of zero sends an empty
    /// packet.
    fn send(&mut self, length: usize) -> Result<()>;
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Container {
    pub length: u32,
    pub kind: ContainerType,
    pub code: u16,
    pub transaction_id: u32,
}

/// Reads what the computer sends.
#[derive(Default)]
pub(crate) struct Parser {
    received: usize,
    offset: usize,
    is_end: bool,
}

impl Parser {
    fn flush(&mut self, transport: &mut impl Transport) -> Result<()> {
        if self.is_end {
            return Err(Error::EndOfTransmission);
        }
        self.offset = 0;
        let result = transport.receive();
        self.received = *result.as_ref().unwrap_or(&0);
        self.is_end = self.received < transport.received().len();
        result.map(drop)
    }

    /// Reads until the computer is done. A failure of the last transfer does not count.
    pub fn finalize(&mut self, transport: &mut impl Transport) -> Result<()> {
        loop {
            let result = self.flush(transport);
            if self.is_end {
                return Ok(());
            }
            result?;
        }
    }

    /// Fills the output. `count` says how far it got, also on failure.
    pub fn read(
        &mut self,
        transport: &mut impl Transport,
        output: &mut [u8],
        count: &mut usize,
    ) -> Result<()> {
        *count = 0;
        while *count < output.len() {
            if self.offset == self.received {
                self.flush(transport)?;
            }
            let length = (output.len() - *count).min(self.received - self.offset);
            output[*count..][..length]
                .copy_from_slice(&transport.received()[self.offset..][..length]);
            *count += length;
            self.offset += length;
        }
        Ok(())
    }

    fn array<const N: usize>(&mut self, transport: &mut impl Transport) -> Result<[u8; N]> {
        let mut bytes = [0; N];
        self.read(transport, &mut bytes, &mut 0)?;
        Ok(bytes)
    }

    pub fn u8(&mut self, transport: &mut impl Transport) -> Result<u8> {
        self.array(transport).map(u8::from_le_bytes)
    }

    pub fn u16(&mut self, transport: &mut impl Transport) -> Result<u16> {
        self.array(transport).map(u16::from_le_bytes)
    }

    pub fn u32(&mut self, transport: &mut impl Transport) -> Result<u32> {
        self.array(transport).map(u32::from_le_bytes)
    }

    pub fn u64(&mut self, transport: &mut impl Transport) -> Result<u64> {
        self.array(transport).map(u64::from_le_bytes)
    }

    pub fn container(&mut self, transport: &mut impl Transport) -> Result<Container> {
        Ok(Container {
            length: self.u32(transport)?,
            kind: ContainerType(self.u16(transport)?),
            code: self.u16(transport)?,
            transaction_id: self.u32(transport)?,
        })
    }

    /// Reads a string as UTF-8, up to its terminator.
    pub fn string(&mut self, transport: &mut impl Transport) -> Result<Vec<u8>> {
        let mut units = [0; STRING_MAX_LENGTH];
        let length = usize::from(self.u8(transport)?);
        for unit in &mut units[..length] {
            *unit = self.u16(transport)?;
        }
        let units = units[..length]
            .iter()
            .copied()
            .take_while(|&unit| unit != 0);
        let mut text = Vec::new();
        for character in char::decode_utf16(units) {
            let character = character.unwrap_or(char::REPLACEMENT_CHARACTER);
            text.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
        }
        Ok(text)
    }
}

/// Sends containers. Data collects in the send buffer and leaves when the buffer is full.
pub(crate) struct Builder<'a, T: Transport> {
    transport: &'a mut T,
    transmitted: u32,
    offset: usize,
}

impl<'a, T: Transport> Builder<'a, T> {
    pub fn new(transport: &'a mut T) -> Self {
        Self {
            transport,
            transmitted: 0,
            offset: 0,
        }
    }

    fn flush(&mut self) -> Result<()> {
        let length = core::mem::take(&mut self.offset);
        self.transmitted = self.transmitted.wrapping_add(length as u32);
        self.transport.send(length)
    }

    /// Sends the rest, and an empty packet if the computer could not see the end otherwise.
    pub fn commit(&mut self) -> Result<()> {
        if self.offset > 0 {
            self.flush()?;
        }
        if self
            .transmitted
            .is_multiple_of(USB_BULK_HIGH_SPEED_MAX_PACKET_LENGTH.into())
        {
            self.flush()?;
        }
        Ok(())
    }

    pub fn add(&mut self, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            let buffer = self.transport.send_buffer();
            let size = buffer.len();
            let length = data.len().min(size - self.offset);
            buffer[self.offset..][..length].copy_from_slice(&data[..length]);
            self.offset += length;
            data = &data[length..];
            if self.offset == size {
                self.flush()?;
            }
        }
        Ok(())
    }

    fn header(
        &mut self,
        request: Container,
        kind: ContainerType,
        code: u16,
        length: u32,
    ) -> Result<()> {
        self.add(&length.to_le_bytes())?;
        self.add(&kind.0.to_le_bytes())?;
        self.add(&code.to_le_bytes())?;
        self.add(&request.transaction_id.to_le_bytes())
    }

    /// Starts the data of an operation. A length that does not fit is sent as the largest one,
    /// which makes the computer read to the end of the transfer.
    pub fn data_header(&mut self, request: Container, size: u64) -> Result<()> {
        let length = size.saturating_add(USB_BULK_HEADER_LENGTH.into());
        let length = u32::try_from(length).unwrap_or(u32::MAX);
        self.header(request, ContainerType::DATA, request.code, length)
    }

    pub fn response(
        &mut self,
        request: Container,
        code: ResponseCode,
        parameters: &[u8],
    ) -> Result<()> {
        let length = USB_BULK_HEADER_LENGTH + parameters.len() as u32;
        self.header(request, ContainerType::RESPONSE, code.0, length)?;
        self.add(parameters)
    }
}

/// A data set whose length has to be known before it is sent.
#[derive(Default)]
pub(crate) struct DataSet(pub Vec<u8>);

impl DataSet {
    pub fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    pub fn u16(&mut self, value: u16) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub fn u128(&mut self, value: u128) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub fn array(&mut self, values: &[u16]) {
        self.u32(values.len() as u32);
        for &value in values {
            self.u16(value);
        }
    }

    /// Adds UTF-8 text as a UTF-16 string, cut between characters if it is too long. Bytes that
    /// are not UTF-8 each become one character.
    pub fn string(&mut self, text: &[u8]) {
        let mut units = [0; STRING_MAX_LENGTH - 1];
        let mut length = 0;
        let characters = text.utf8_chunks().flat_map(|chunk| {
            let invalid = chunk.invalid().iter().copied().map(char::from);
            chunk.valid().chars().chain(invalid)
        });
        for character in characters {
            let end = length + character.len_utf16();
            if end > units.len() {
                break;
            }
            character.encode_utf16(&mut units[length..end]);
            length = end;
        }
        if length == 0 {
            self.u8(0);
            return;
        }
        self.u8(length as u8 + 1);
        for &unit in &units[..length] {
            self.u16(unit);
        }
        self.u16(0);
    }
}
