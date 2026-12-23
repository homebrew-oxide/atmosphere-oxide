// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The operations of the Media Transfer Protocol.

use crate::data::{DataSet, Parser};
use crate::database::Object;
use crate::ptp::{
    DataTypeCode, ObjectFormatCode, ObjectPropertyCode, PropertyFormFlag, PropertyGetSetFlag,
    PropertyGroupCode, ResponseCode,
};
use crate::responder::{STORAGE_ID_SD_CARD, file_name};
use crate::{EntryType, Error, FileSystem, Responder, Result, Transport};

const SUPPORTED_PROPERTIES: [ObjectPropertyCode; 6] = [
    ObjectPropertyCode::STORAGE_ID,
    ObjectPropertyCode::OBJECT_FORMAT,
    ObjectPropertyCode::OBJECT_SIZE,
    ObjectPropertyCode::OBJECT_FILE_NAME,
    ObjectPropertyCode::PARENT_OBJECT,
    ObjectPropertyCode::PERSISTENT_UNIQUE_OBJECT_IDENTIFIER,
];

/// The property code that stands for all properties.
const ALL_PROPERTIES: u32 = u32::MAX;

fn supported(code: u16) -> Result<ObjectPropertyCode> {
    let code = ObjectPropertyCode(code);
    if SUPPORTED_PROPERTIES.contains(&code) {
        Ok(code)
    } else {
        Err(Error::UnknownPropertyCode)
    }
}

fn data_type(property: ObjectPropertyCode) -> DataTypeCode {
    match property {
        ObjectPropertyCode::PERSISTENT_UNIQUE_OBJECT_IDENTIFIER => DataTypeCode::U128,
        ObjectPropertyCode::OBJECT_SIZE => DataTypeCode::U64,
        ObjectPropertyCode::OBJECT_FORMAT => DataTypeCode::U16,
        ObjectPropertyCode::OBJECT_FILE_NAME => DataTypeCode::STRING,
        _ => DataTypeCode::U32,
    }
}

impl<T: Transport, F: FileSystem> Responder<T, F> {
    pub(crate) fn get_object_props_supported(&mut self, mut parser: Parser) -> Result<()> {
        parser.finalize(&mut self.transport)?;
        let mut data = DataSet::default();
        data.array(&SUPPORTED_PROPERTIES.map(|property| property.0));
        self.reply(&data)
    }

    pub(crate) fn get_object_prop_desc(&mut self, mut parser: Parser) -> Result<()> {
        let property = parser.u16(&mut self.transport)?;
        let _object_format = parser.u16(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;
        let property = supported(property)?;

        let mut data = DataSet::default();
        data.u16(property.0);
        data.u16(data_type(property).0);
        let access = if property == ObjectPropertyCode::OBJECT_FILE_NAME {
            PropertyGetSetFlag::GET_SET
        } else {
            PropertyGetSetFlag::GET
        };
        data.u8(access.0);
        // The default value.
        match property {
            ObjectPropertyCode::PERSISTENT_UNIQUE_OBJECT_IDENTIFIER => data.u128(0),
            ObjectPropertyCode::OBJECT_SIZE => data.u64(0),
            ObjectPropertyCode::OBJECT_FORMAT => data.u16(ObjectFormatCode::UNDEFINED.0),
            ObjectPropertyCode::OBJECT_FILE_NAME => data.string(b""),
            _ => data.u32(STORAGE_ID_SD_CARD),
        }
        data.u32(PropertyGroupCode::DEFAULT.0);
        data.u8(PropertyFormFlag::NONE.0);
        self.reply(&data)
    }

    fn property_value(
        &mut self,
        data: &mut DataSet,
        object: Object,
        object_id: u32,
        path: &[u8],
        property: ObjectPropertyCode,
    ) -> Result<()> {
        match property {
            ObjectPropertyCode::PERSISTENT_UNIQUE_OBJECT_IDENTIFIER => data.u128(object_id.into()),
            ObjectPropertyCode::OBJECT_SIZE => data.u64(self.object_size(path)? as u64),
            ObjectPropertyCode::STORAGE_ID => data.u32(STORAGE_ID_SD_CARD),
            ObjectPropertyCode::PARENT_OBJECT => data.u32(self.database.parent_id(object)),
            ObjectPropertyCode::OBJECT_FORMAT => {
                let format = if self.fs.entry_type(path)? == EntryType::File {
                    ObjectFormatCode::UNDEFINED
                } else {
                    ObjectFormatCode::ASSOCIATION
                };
                data.u16(format.0);
            }
            ObjectPropertyCode::OBJECT_FILE_NAME => data.string(file_name(path)),
            _ => return Err(Error::UnknownPropertyCode),
        }
        Ok(())
    }

    pub(crate) fn get_object_prop_value(&mut self, mut parser: Parser) -> Result<()> {
        let object_id = parser.u32(&mut self.transport)?;
        let property = parser.u16(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;
        let property = supported(property)?;
        let object = self.object(object_id)?;
        let path = self.path(object);

        let mut data = DataSet::default();
        self.property_value(&mut data, object, object_id, &path, property)?;
        self.reply(&data)
    }

    pub(crate) fn get_object_prop_list(&mut self, mut parser: Parser) -> Result<()> {
        let transport = &mut self.transport;
        let object_id = parser.u32(transport)?;
        let object_format = parser.u32(transport)?;
        let requested = parser.u32(transport)?;
        let group = parser.u32(transport)?;
        let depth = parser.u32(transport)?;
        parser.finalize(transport)?;

        if object_format != 0 {
            return Err(Error::InvalidArgument);
        }
        if requested != ALL_PROPERTIES {
            supported(requested as u16)?;
        }
        if group != PropertyGroupCode::DEFAULT.0 {
            return Err(Error::GroupSpecified);
        }
        if depth != 0 {
            return Err(Error::DepthSpecified);
        }
        let object = self.object(object_id)?;
        let path = self.path(object);

        let included = SUPPORTED_PROPERTIES
            .into_iter()
            .filter(|property| requested == ALL_PROPERTIES || u32::from(property.0) == requested);
        let mut data = DataSet::default();
        data.u32(included.clone().count() as u32);
        for property in included {
            data.u32(object_id);
            data.u16(property.0);
            data.u16(data_type(property).0);
            self.property_value(&mut data, object, object_id, &path, property)?;
        }
        self.reply(&data)
    }

    pub(crate) fn set_object_prop_value(&mut self, mut parser: Parser) -> Result<()> {
        let object_id = parser.u32(&mut self.transport)?;
        let property = ObjectPropertyCode(parser.u16(&mut self.transport)?);
        parser.finalize(&mut self.transport)?;

        let mut parser = Parser::default();
        self.data_phase(&mut parser)?;
        if property != ObjectPropertyCode::OBJECT_FILE_NAME {
            return Err(Error::UnknownPropertyCode);
        }
        let object = self.object(object_id)?;
        let name = parser.string(&mut self.transport)?;
        parser.finalize(&mut self.transport)?;
        if name.is_empty() || name.contains(&b'/') {
            return Err(Error::InvalidPropertyValue);
        }

        let path = self.path(object);
        let parent_path = &path[..path.len() - file_name(&path).len() - 1];
        let parent_id = self.database.parent_id(object);
        // Not found by path until it is registered, so that a change of case gets a new record.
        let renamed = self.database.allocate(parent_path, &name, parent_id)?;
        let new_path = self.path(renamed);
        let replaced = self.database.find(&new_path);

        let result = self.fs.entry_type(&path).and_then(|entry_type| {
            if entry_type == EntryType::Directory {
                self.fs.rename_directory(&path, &new_path)
            } else {
                self.fs.rename_file(&path, &new_path)
            }
        });
        if let Err(error) = result {
            self.database.delete(renamed);
            return Err(error);
        }

        // An object that had the new path cannot exist any more.
        if let Some(replaced) = replaced.filter(|&replaced| replaced != object) {
            self.database.delete(replaced);
        }
        self.database.delete(object);
        self.database.register(renamed, Some(object_id));
        self.respond(ResponseCode::OK)
    }
}
