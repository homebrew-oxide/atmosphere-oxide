// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The extensions of Android for reading and writing parts of files.

use crate::data::{Builder, Parser};
use crate::ptp::ResponseCode;
use crate::{Error, FileSystem, OpenMode, Responder, Result, Transport};

impl<T: Transport, F: FileSystem> Responder<T, F> {
    pub(crate) fn get_partial_object64(&mut self, mut parser: Parser) -> Result<()> {
        let object_id = parser.u32(&mut self.transport)?;
        let offset = parser.u64(&mut self.transport)?;
        let size = parser.u32(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;
        let object = self.object(object_id)?;

        let mut file = self
            .fs
            .open_file(self.database.path(object), OpenMode::Read)?;
        let file_size = self.fs.file_size(&mut file)? as u64;
        if size == 0 || offset.checked_add(size.into()).is_none() || offset > file_size {
            return Err(Error::InvalidArgument);
        }
        let mut remaining = u64::from(size).min(file_size - offset);

        let mut builder = Builder::new(&mut self.transport);
        builder.data_header(self.request, remaining)?;
        let mut offset = offset as i64;
        loop {
            let length = remaining.min(self.file_buffer.len() as u64) as usize;
            let buffer = &mut self.file_buffer[..length];
            let read = self.fs.read_file(&mut file, offset, buffer)?;
            remaining -= read as u64;
            offset += read as i64;
            builder.add(&self.file_buffer[..read])?;
            if read < self.file_buffer.len() || remaining == 0 {
                break;
            }
        }
        builder.commit()?;
        self.respond(ResponseCode::OK)
    }

    pub(crate) fn send_partial_object(&mut self, mut parser: Parser) -> Result<()> {
        let object_id = parser.u32(&mut self.transport)?;
        let offset = parser.u64(&mut self.transport)?;
        let size = parser.u32(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;
        let object = self.object(object_id)?;

        let mut file = self
            .fs
            .open_file(self.database.path(object), OpenMode::Append)?;
        let file_size = self.fs.file_size(&mut file)? as u64;
        if size == 0 || offset.checked_add(size.into()).is_none() || offset > file_size {
            return Err(Error::InvalidArgument);
        }

        let mut parser = Parser::default();
        self.data_phase(&mut parser)?;
        let mut offset = offset as i64;
        let mut remaining = size as usize;
        loop {
            let mut received = 0;
            let result = parser.read(&mut self.transport, &mut self.file_buffer, &mut received);
            let length = remaining.min(received);
            self.fs
                .write_file(&mut file, offset, &self.file_buffer[..length])?;
            remaining -= length;
            offset += length as i64;
            if result == Err(Error::EndOfTransmission) || remaining == 0 {
                break;
            }
            result?;
        }
        self.respond(ResponseCode::OK)
    }

    pub(crate) fn truncate_object(&mut self, mut parser: Parser) -> Result<()> {
        let object_id = parser.u32(&mut self.transport)?;
        let size = parser.u64(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;
        let object = self.object(object_id)?;

        let mut file = self
            .fs
            .open_file(self.database.path(object), OpenMode::Write)?;
        self.fs.set_file_size(&mut file, size as i64)?;
        self.respond(ResponseCode::OK)
    }

    /// Begin and end of an edit. There are no transactions, so only the object is checked.
    pub(crate) fn edit_object(&mut self, mut parser: Parser) -> Result<()> {
        let object_id = parser.u32(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;
        self.object(object_id)?;
        self.respond(ResponseCode::OK)
    }
}
