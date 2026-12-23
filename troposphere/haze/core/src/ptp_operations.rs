// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The operations of the Picture Transfer Protocol.

use crate::data::{Builder, DataSet, Parser};
use crate::ptp::{
    AccessCapability, AssociationType, FilesystemType, GetObjectHandles, ObjectFormatCode,
    OperationCode, ProtectionStatus, ResponseCode, StorageType, USB_BULK_HEADER_LENGTH,
};
use crate::responder::{STORAGE_ID_SD_CARD, file_name};
use crate::{
    DIRECTORY_READ_SIZE, EntryType, Error, FileSystem, OpenMode, Responder, Result, Transport,
};

const STANDARD_VERSION: u16 = 100;
const VENDOR_EXTENSION_ID: u32 = 6;
const VENDOR_EXTENSION_DESCRIPTION: &str = "microsoft.com: 1.0;";
const FUNCTIONAL_MODE_DEFAULT: u16 = 0;
const MANUFACTURER: &str = "Nintendo";
const MODEL: &str = "Nintendo Switch";

const SUPPORTED_OPERATIONS: [OperationCode; 21] = [
    OperationCode::GET_DEVICE_INFO,
    OperationCode::OPEN_SESSION,
    OperationCode::CLOSE_SESSION,
    OperationCode::GET_STORAGE_IDS,
    OperationCode::GET_STORAGE_INFO,
    OperationCode::GET_OBJECT_HANDLES,
    OperationCode::GET_OBJECT_INFO,
    OperationCode::GET_OBJECT,
    OperationCode::SEND_OBJECT_INFO,
    OperationCode::SEND_OBJECT,
    OperationCode::DELETE_OBJECT,
    OperationCode::MTP_GET_OBJECT_PROPS_SUPPORTED,
    OperationCode::MTP_GET_OBJECT_PROP_DESC,
    OperationCode::MTP_GET_OBJECT_PROP_VALUE,
    OperationCode::MTP_SET_OBJECT_PROP_VALUE,
    OperationCode::MTP_GET_OBJ_PROP_LIST,
    OperationCode::ANDROID_GET_PARTIAL_OBJECT64,
    OperationCode::ANDROID_SEND_PARTIAL_OBJECT,
    OperationCode::ANDROID_TRUNCATE_OBJECT,
    OperationCode::ANDROID_BEGIN_EDIT_OBJECT,
    OperationCode::ANDROID_END_EDIT_OBJECT,
];

impl<T: Transport, F: FileSystem> Responder<T, F> {
    pub(crate) fn get_device_info(&mut self) -> Result<()> {
        let mut data = DataSet::default();
        data.u16(STANDARD_VERSION);
        data.u32(VENDOR_EXTENSION_ID);
        data.u16(STANDARD_VERSION);
        data.string(VENDOR_EXTENSION_DESCRIPTION.as_bytes());
        data.u16(FUNCTIONAL_MODE_DEFAULT);
        data.array(&SUPPORTED_OPERATIONS.map(|code| code.0));
        // No events, device properties or capture formats.
        data.array(&[]);
        data.array(&[]);
        data.array(&[]);
        data.array(&[
            ObjectFormatCode::UNDEFINED.0,
            ObjectFormatCode::ASSOCIATION.0,
        ]);
        data.string(MANUFACTURER.as_bytes());
        data.string(MODEL.as_bytes());
        data.string(self.properties.firmware_version.as_bytes());
        data.string(self.properties.serial_number.as_bytes());
        self.reply(&data)
    }

    pub(crate) fn open_session(&mut self, mut parser: Parser) -> Result<()> {
        parser.finalize(&mut self.transport)?;
        self.close_session();

        self.is_session_open = true;
        self.open_database();
        let (root, _) = self
            .database
            .create_or_find(b"", b"", GetObjectHandles::ROOT_PARENT.0)?;
        self.database.register(root, Some(STORAGE_ID_SD_CARD));
        self.respond(ResponseCode::OK)
    }

    pub(crate) fn close_session_operation(&mut self, mut parser: Parser) -> Result<()> {
        parser.finalize(&mut self.transport)?;
        self.close_session();
        self.respond(ResponseCode::OK)
    }

    pub(crate) fn get_storage_ids(&mut self, mut parser: Parser) -> Result<()> {
        parser.finalize(&mut self.transport)?;
        let mut data = DataSet::default();
        data.u32(1);
        data.u32(STORAGE_ID_SD_CARD);
        self.reply(&data)
    }

    pub(crate) fn get_storage_info(&mut self, mut parser: Parser) -> Result<()> {
        let storage_id = parser.u32(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;
        if storage_id != STORAGE_ID_SD_CARD {
            return Err(Error::InvalidStorageId);
        }
        let total = self.fs.total_space(b"/")?;
        let free = self.fs.free_space(b"/")?;

        let mut data = DataSet::default();
        data.u16(StorageType::FIXED_RAM.0);
        data.u16(FilesystemType::GENERIC_HIERARCHICAL.0);
        data.u16(AccessCapability::READ_WRITE.0);
        data.u64(total as u64);
        data.u64(free as u64);
        data.u32(0);
        data.string(b"SD Card");
        data.string(b"");
        self.reply(&data)
    }

    pub(crate) fn get_object_handles(&mut self, mut parser: Parser) -> Result<()> {
        let mut storage_id = parser.u32(&mut self.transport)?;
        let _object_format = parser.u32(&mut self.transport)?;
        let mut parent_id = parser.u32(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;

        if storage_id == GetObjectHandles::ALL_STORAGE.0 {
            storage_id = STORAGE_ID_SD_CARD;
        }
        if parent_id == GetObjectHandles::ROOT_PARENT.0 {
            parent_id = storage_id;
        }
        let object = self.object(parent_id)?;
        let path = self.path(object);
        let parent_id = self.database.id(object);

        let mut directory = self.fs.open_directory(&path)?;
        let count = self.fs.entry_count(&mut directory)?;

        let mut builder = Builder::new(&mut self.transport);
        let size = size_of::<u32>() as u64 * (1 + count as u64);
        builder.data_header(self.request, size)?;
        builder.add(&(count as u32).to_le_bytes())?;
        loop {
            self.names.clear();
            let read = self.fs.read_directory(&mut directory, &mut self.names)?;
            for name in self.names.split(|&byte| byte == 0).take(read) {
                let id = self.database.create_and_register(&path, name, parent_id)?;
                builder.add(&id.to_le_bytes())?;
            }
            if read < DIRECTORY_READ_SIZE {
                break;
            }
        }
        builder.commit()?;
        self.respond(ResponseCode::OK)
    }

    /// Zero for folders.
    pub(crate) fn object_size(&mut self, path: &[u8]) -> Result<i64> {
        if self.fs.entry_type(path)? == EntryType::Directory {
            return Ok(0);
        }
        let mut file = self.fs.open_file(path, OpenMode::Read)?;
        self.fs.file_size(&mut file)
    }

    pub(crate) fn get_object_info(&mut self, mut parser: Parser) -> Result<()> {
        let object_id = parser.u32(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;
        let object = self.object(object_id)?;
        let path = self.path(object);

        let (name, size, parent_id, is_directory) = if object_id == STORAGE_ID_SD_CARD {
            (&b"SD Card"[..], 0, GetObjectHandles::ROOT_PARENT.0, true)
        } else {
            let entry_type = self.fs.entry_type(&path)?;
            let mut size = 0;
            if entry_type == EntryType::File {
                let mut file = self.fs.open_file(&path, OpenMode::Read)?;
                size = self.fs.file_size(&mut file)?;
            }
            (
                file_name(&path),
                size,
                self.database.parent_id(object),
                entry_type == EntryType::Directory,
            )
        };
        let (format, association) = if is_directory {
            (
                ObjectFormatCode::ASSOCIATION,
                AssociationType::GENERIC_FOLDER,
            )
        } else {
            (ObjectFormatCode::UNDEFINED, AssociationType::UNDEFINED)
        };

        let mut data = DataSet::default();
        data.u32(STORAGE_ID_SD_CARD);
        data.u16(format.0);
        data.u16(ProtectionStatus::NO_PROTECTION.0);
        // The largest value stands for a size that does not fit.
        data.u32(u32::try_from(size).unwrap_or(u32::MAX));
        // The thumbnail and image fields.
        data.u16(0);
        for _ in 0..6 {
            data.u32(0);
        }
        data.u32(parent_id);
        data.u16(association.0);
        // Association description and sequence number.
        data.u32(0);
        data.u32(0);
        data.string(name);
        // Capture date, modification date and keywords.
        data.string(b"");
        data.string(b"");
        data.string(b"");
        self.reply(&data)
    }

    pub(crate) fn get_object(&mut self, mut parser: Parser) -> Result<()> {
        let object_id = parser.u32(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;
        let object = self.object(object_id)?;

        let mut file = self
            .fs
            .open_file(self.database.path(object), OpenMode::Read)?;
        let size = self.fs.file_size(&mut file)?;

        let mut builder = Builder::new(&mut self.transport);
        builder.data_header(self.request, size as u64)?;
        let mut offset = 0;
        loop {
            let read = self
                .fs
                .read_file(&mut file, offset, &mut self.file_buffer)?;
            offset += read as i64;
            builder.add(&self.file_buffer[..read])?;
            if read < self.file_buffer.len() {
                break;
            }
        }
        builder.commit()?;
        self.respond(ResponseCode::OK)
    }

    pub(crate) fn send_object_info(&mut self, mut parser: Parser) -> Result<()> {
        let storage_id = parser.u32(&mut self.transport)?;
        let mut parent_id = parser.u32(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;

        let mut parser = Parser::default();
        self.data_phase(&mut parser)?;
        let transport = &mut self.transport;
        let _storage_id = parser.u32(transport)?;
        let format = ObjectFormatCode(parser.u16(transport)?);
        // Protection, size, the thumbnail and image fields, parent, association and sequence.
        parser.read(transport, &mut [0; 46], &mut 0)?;
        let name = parser.string(transport)?;
        // Capture date, modification date and keywords.
        for _ in 0..3 {
            parser.string(transport)?;
        }
        parser.finalize(transport)?;

        if parent_id == GetObjectHandles::ROOT_PARENT.0 {
            parent_id = storage_id;
        }
        let parent = self.object(parent_id)?;
        let parent_path = self.path(parent);
        let parent_object_id = self.database.id(parent);
        let (object, is_new) =
            self.database
                .create_or_find(&parent_path, &name, parent_object_id)?;
        let object_id = self.database.register(object, None);

        let path = self.path(object);
        let created = if format == ObjectFormatCode::ASSOCIATION {
            self.fs.create_directory(&path).map(|()| 0)
        } else {
            self.fs.create_file(&path).map(|()| object_id)
        };
        match created {
            Ok(id) => self.send_object_id = id,
            Err(error) => {
                if is_new {
                    self.database.delete(object);
                }
                return Err(error);
            }
        }

        let response_parent = if parent_id == storage_id {
            0
        } else {
            parent_id
        };
        let mut parameters = DataSet::default();
        parameters.u32(STORAGE_ID_SD_CARD);
        parameters.u32(response_parent);
        parameters.u32(object_id);
        self.respond_with(ResponseCode::OK, &parameters.0)
    }

    pub(crate) fn send_object(&mut self, parser: Parser) -> Result<()> {
        let result = self.receive_object(parser);
        self.send_object_id = 0;
        result
    }

    fn receive_object(&mut self, mut parser: Parser) -> Result<()> {
        parser.finalize(&mut self.transport)?;
        let mut parser = Parser::default();
        let header = self.data_phase(&mut parser)?;
        let object = self.object(self.send_object_id)?;

        let mut file = self
            .fs
            .open_file(self.database.path(object), OpenMode::Append)?;
        self.fs.set_file_size(&mut file, 0)?;
        // Allocating the announced size at once is faster than growing the file.
        if header.length > USB_BULK_HEADER_LENGTH {
            let size = header.length - USB_BULK_HEADER_LENGTH;
            self.fs.set_file_size(&mut file, size.into())?;
        }

        let mut offset = 0;
        loop {
            let mut received = 0;
            let result = parser.read(&mut self.transport, &mut self.file_buffer, &mut received);
            self.fs
                .write_file(&mut file, offset, &self.file_buffer[..received])?;
            offset += received as i64;
            match result {
                Err(Error::EndOfTransmission) => break,
                result => result?,
            }
        }
        self.fs.set_file_size(&mut file, offset)?;
        self.respond(ResponseCode::OK)
    }

    pub(crate) fn delete_object(&mut self, mut parser: Parser) -> Result<()> {
        let object_id = parser.u32(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;
        if object_id == STORAGE_ID_SD_CARD {
            return Err(Error::InvalidObjectId);
        }
        let object = self.object(object_id)?;
        let path = self.path(object);
        if self.fs.entry_type(&path)? == EntryType::Directory {
            self.fs.delete_directory_recursively(&path)?;
        } else {
            self.fs.delete_file(&path)?;
        }
        self.database.delete(object);
        self.respond(ResponseCode::OK)
    }
}
