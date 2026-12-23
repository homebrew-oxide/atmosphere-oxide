// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The session: reads one request after another and answers it.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;

use crate::data::{Builder, Container, DataSet, Parser};
use crate::database::{Database, Object};
use crate::ptp::{ContainerType, OperationCode, ResponseCode};
use crate::{Error, FileSystem, HeapUsage, Result, Stop, Transport};

/// The size of both USB buffers and of the buffer for files.
pub const BUFFER_SIZE: usize = 1024 * 1024;

pub const INTERFACE_CLASS: u8 = 0x06;
pub const INTERFACE_SUBCLASS: u8 = 0x01;
pub const INTERFACE_PROTOCOL: u8 = 0x01;

/// A pair of ids that libmtp knows.
pub const USB_VENDOR_ID: u16 = 0x057E;
pub const USB_PRODUCT_ID: u16 = 0x201D;

/// The only storage, and the object that is its root folder.
pub const STORAGE_ID_SD_CARD: u32 = 0xFFFF_FFFE;

/// What GetDeviceInfo tells about the console.
#[derive(Clone, Debug, Default)]
pub struct DeviceProperties {
    pub firmware_version: String,
    pub serial_number: String,
}

pub struct Responder<T: Transport, F: FileSystem> {
    pub(crate) transport: T,
    pub(crate) fs: F,
    pub(crate) database: Database,
    pub(crate) properties: DeviceProperties,
    pub(crate) request: Container,
    pub(crate) send_object_id: u32,
    pub(crate) is_session_open: bool,
    pub(crate) file_buffer: Vec<u8>,
    pub(crate) names: Vec<u8>,
    heap_block_size: usize,
}

impl<T: Transport, F: FileSystem> core::fmt::Debug for Responder<T, F> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Responder")
            .field("is_session_open", &self.is_session_open)
            .finish_non_exhaustive()
    }
}

impl<T: Transport, F: FileSystem> Responder<T, F> {
    /// `heap_block_size` comes from [`heap_block_size`](crate::heap_block_size).
    pub fn new(
        mut transport: T,
        fs: F,
        properties: DeviceProperties,
        heap_block_size: usize,
    ) -> Self {
        let file_buffer = alloc::vec![0; transport.send_buffer().len()];
        Self {
            transport,
            fs,
            database: Database::default(),
            properties,
            request: Container::default(),
            send_object_id: 0,
            is_session_open: false,
            file_buffer,
            names: Vec::new(),
            heap_block_size,
        }
    }

    /// Follows how full the object heap is.
    pub fn heap_usage(&self) -> Rc<Cell<HeapUsage>> {
        self.database.usage()
    }

    pub fn transport(&mut self) -> &mut T {
        &mut self.transport
    }

    pub fn fs(&mut self) -> &mut F {
        &mut self.fs
    }

    /// Serves requests until the program has to stop. Other failures only end the session.
    pub fn run(&mut self) -> Stop {
        loop {
            if let Err(Error::Stop(stop)) = self.handle_request() {
                return stop;
            }
        }
    }

    /// Serves one request. An error means that the session is closed.
    pub fn handle_request(&mut self) -> Result<()> {
        let result = self.dispatch().or_else(|error| {
            let code = match error {
                Error::UnknownRequestType | Error::InvalidArgument | Error::Fs => {
                    ResponseCode::GENERAL_ERROR
                }
                Error::SessionNotOpen => ResponseCode::SESSION_NOT_OPEN,
                Error::OperationNotSupported => ResponseCode::OPERATION_NOT_SUPPORTED,
                Error::InvalidStorageId => ResponseCode::INVALID_STORAGE_ID,
                Error::InvalidObjectId => ResponseCode::INVALID_OBJECT_HANDLE,
                Error::UnknownPropertyCode => ResponseCode::MTP_OBJECT_PROP_NOT_SUPPORTED,
                Error::InvalidPropertyValue => ResponseCode::MTP_INVALID_OBJECT_PROP_VALUE,
                Error::GroupSpecified => ResponseCode::MTP_SPECIFICATION_BY_GROUP_UNSUPPORTED,
                Error::DepthSpecified => ResponseCode::MTP_SPECIFICATION_BY_DEPTH_UNSUPPORTED,
                Error::Stop(_) | Error::Io | Error::EndOfTransmission | Error::OutOfMemory => {
                    return Err(error);
                }
            };
            self.respond(code)
        });
        if result.is_err() {
            self.close_session();
        }
        result
    }

    fn dispatch(&mut self) -> Result<()> {
        let mut parser = Parser::default();
        self.request = parser.container(&mut self.transport)?;
        if self.request.kind != ContainerType::COMMAND {
            return Err(Error::UnknownRequestType);
        }
        let code = OperationCode(self.request.code);
        if !self.is_session_open
            && code != OperationCode::OPEN_SESSION
            && code != OperationCode::GET_DEVICE_INFO
        {
            return Err(Error::SessionNotOpen);
        }
        match code {
            OperationCode::GET_DEVICE_INFO => self.get_device_info(),
            OperationCode::OPEN_SESSION => self.open_session(parser),
            OperationCode::CLOSE_SESSION => self.close_session_operation(parser),
            OperationCode::GET_STORAGE_IDS => self.get_storage_ids(parser),
            OperationCode::GET_STORAGE_INFO => self.get_storage_info(parser),
            OperationCode::GET_OBJECT_HANDLES => self.get_object_handles(parser),
            OperationCode::GET_OBJECT_INFO => self.get_object_info(parser),
            OperationCode::GET_OBJECT => self.get_object(parser),
            OperationCode::SEND_OBJECT_INFO => self.send_object_info(parser),
            OperationCode::SEND_OBJECT => self.send_object(parser),
            OperationCode::DELETE_OBJECT => self.delete_object(parser),
            OperationCode::MTP_GET_OBJECT_PROPS_SUPPORTED => {
                self.get_object_props_supported(parser)
            }
            OperationCode::MTP_GET_OBJECT_PROP_DESC => self.get_object_prop_desc(parser),
            OperationCode::MTP_GET_OBJECT_PROP_VALUE => self.get_object_prop_value(parser),
            OperationCode::MTP_SET_OBJECT_PROP_VALUE => self.set_object_prop_value(parser),
            OperationCode::MTP_GET_OBJ_PROP_LIST => self.get_object_prop_list(parser),
            OperationCode::ANDROID_GET_PARTIAL_OBJECT64 => self.get_partial_object64(parser),
            OperationCode::ANDROID_SEND_PARTIAL_OBJECT => self.send_partial_object(parser),
            OperationCode::ANDROID_TRUNCATE_OBJECT => self.truncate_object(parser),
            OperationCode::ANDROID_BEGIN_EDIT_OBJECT | OperationCode::ANDROID_END_EDIT_OBJECT => {
                self.edit_object(parser)
            }
            _ => Err(Error::OperationNotSupported),
        }
    }

    pub(crate) fn open_database(&mut self) {
        self.database.initialize(self.heap_block_size);
    }

    pub(crate) fn close_session(&mut self) {
        if self.is_session_open {
            self.is_session_open = false;
            self.database.finalize();
        }
    }

    pub(crate) fn respond(&mut self, code: ResponseCode) -> Result<()> {
        self.respond_with(code, &[])
    }

    pub(crate) fn respond_with(&mut self, code: ResponseCode, parameters: &[u8]) -> Result<()> {
        let mut builder = Builder::new(&mut self.transport);
        builder.response(self.request, code, parameters)?;
        builder.commit()
    }

    /// Sends the data of an operation and then the success response.
    pub(crate) fn reply(&mut self, data: &DataSet) -> Result<()> {
        let mut builder = Builder::new(&mut self.transport);
        builder.data_header(self.request, data.0.len() as u64)?;
        builder.add(&data.0)?;
        builder.commit()?;
        self.respond(ResponseCode::OK)
    }

    /// Reads the header of the data that the computer sends for the current request.
    pub(crate) fn data_phase(&mut self, parser: &mut Parser) -> Result<Container> {
        let header = parser.container(&mut self.transport)?;
        if header.kind != ContainerType::DATA {
            return Err(Error::UnknownRequestType);
        }
        if header.code != self.request.code || header.transaction_id != self.request.transaction_id
        {
            return Err(Error::OperationNotSupported);
        }
        Ok(header)
    }

    pub(crate) fn object(&self, object_id: u32) -> Result<Object> {
        self.database.get(object_id).ok_or(Error::InvalidObjectId)
    }

    pub(crate) fn path(&self, object: Object) -> Vec<u8> {
        self.database.path(object).to_vec()
    }
}

/// The last part of a path.
pub(crate) fn file_name(path: &[u8]) -> &[u8] {
    path.rsplit(|&byte| byte == b'/').next().unwrap_or_default()
}
