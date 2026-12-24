// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The latest fields of every category.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;

use ams_results::{Result, erpt};

use crate::{
    ArrayRange, CategoryId, ContextEntry, DEFAULT_DATA_SIZE, FieldEntry, FieldId, FieldType,
    FieldValue, MAX_ARRAY_SIZE, MAX_DATA_SIZE, MAX_FIELDS,
};

/// The fields of a category with their strings and arrays.
pub struct ContextRecord {
    category: CategoryId,
    fields: Vec<FieldEntry>,
    data: Vec<u8>,
    max_data_size: usize,
}

impl ContextRecord {
    /// Makes a record without fields that has room for [`DEFAULT_DATA_SIZE`] bytes of strings and
    /// arrays.
    pub fn new(category: CategoryId) -> Result<Self> {
        Self::with_data_size(category, DEFAULT_DATA_SIZE)
    }

    /// Makes a record without fields that has room for `size` bytes of strings and arrays.
    pub fn with_data_size(category: CategoryId, size: usize) -> Result<Self> {
        let mut fields = Vec::new();
        let mut data = Vec::new();
        if fields.try_reserve_exact(MAX_FIELDS).is_err() || data.try_reserve_exact(size).is_err() {
            return Err(erpt::OUT_OF_MEMORY);
        }
        Ok(Self {
            category,
            fields,
            data,
            max_data_size: size,
        })
    }

    /// Checks what a client sent. The record has no room for more strings and arrays.
    #[doc(alias = "Initialize")]
    pub fn from_entry(entry: &ContextEntry, data: Vec<u8>) -> Result<Self> {
        if data.len() > MAX_DATA_SIZE {
            return Err(erpt::INVALID_ARGUMENT);
        }
        let fields = usize::try_from(entry.field_count).ok();
        let fields = fields.and_then(|count| entry.fields.get(..count));
        let fields = fields.ok_or(erpt::INVALID_ARGUMENT)?;
        if entry.category.index().is_none() {
            return Err(erpt::INVALID_ARGUMENT);
        }
        for field in fields {
            check_field(field, entry.category, data.len())?;
        }

        let mut record = Self {
            category: entry.category,
            fields: Vec::new(),
            max_data_size: data.len(),
            data,
        };
        if record.fields.try_reserve_exact(MAX_FIELDS).is_err() {
            return Err(erpt::OUT_OF_MEMORY);
        }
        record.fields.extend_from_slice(fields);
        Ok(record)
    }

    pub const fn category(&self) -> CategoryId {
        self.category
    }

    pub fn fields(&self) -> &[FieldEntry] {
        &self.fields
    }

    /// Returns the first field with an ID.
    pub fn field(&self, id: FieldId) -> Option<&FieldEntry> {
        self.fields.iter().find(|field| field.id == id)
    }

    /// Returns the string or array of a field.
    pub fn array(&self, field: &FieldEntry) -> Option<&[u8]> {
        let range = field.array_range()?;
        self.data
            .get(range.start as usize..)?
            .get(..range.size as usize)
    }

    /// Adds a number or a flag. The type of the value counts, not the one that the field should
    /// have.
    pub fn add(&mut self, id: FieldId, value: impl Into<FieldValue>) -> Result {
        self.push(FieldEntry::new(id, value.into()))
    }

    /// Adds a string.
    pub fn add_string(&mut self, id: FieldId, text: &[u8]) -> Result {
        self.add_array(id, FieldType::STRING, text)
    }

    /// Adds bytes.
    pub fn add_bytes(&mut self, id: FieldId, bytes: &[u8]) -> Result {
        self.add_array(id, FieldType::U8_ARRAY, bytes)
    }

    fn add_array(&mut self, id: FieldId, field_type: FieldType, bytes: &[u8]) -> Result {
        if self.fields.len() == MAX_FIELDS {
            return Err(erpt::OUT_OF_FIELD_SPACE);
        }
        if bytes.len() > self.max_data_size - self.data.len() {
            return Err(erpt::OUT_OF_ARRAY_SPACE);
        }
        let range = ArrayRange {
            start: self.data.len() as u32,
            size: bytes.len() as u32,
        };
        self.data.extend_from_slice(bytes);
        self.push(FieldEntry::with_array(id, field_type, range))
    }

    fn push(&mut self, field: FieldEntry) -> Result {
        if self.fields.len() == MAX_FIELDS {
            return Err(erpt::OUT_OF_FIELD_SPACE);
        }
        self.fields.push(field);
        Ok(())
    }
}

/// Checks a field that a client sent.
fn check_field(field: &FieldEntry, category: CategoryId, data_size: usize) -> Result {
    let info = field.id.info().ok_or(erpt::INVALID_ARGUMENT)?;
    if !field.field_type.is_known() {
        return Err(erpt::INVALID_ARGUMENT);
    }
    if field.field_type != info.field_type {
        return Err(erpt::FIELD_TYPE_MISMATCH);
    }
    if category != info.category {
        return Err(erpt::FIELD_CATEGORY_MISMATCH);
    }
    if let Some(range) = field.array_range() {
        let (start, size) = (range.start as usize, range.size as usize);
        if start + size > data_size || size > MAX_ARRAY_SIZE {
            return Err(erpt::INVALID_ARGUMENT);
        }
    }
    Ok(())
}

impl fmt::Debug for ContextRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContextRecord")
            .field("category", &self.category)
            .field("fields", &self.fields)
            .finish_non_exhaustive()
    }
}

/// The last record of every category.
///
/// They are on the heap, because all of them are too large for the stacks of the program.
#[doc(alias = "Context")]
pub(crate) struct Contexts(Box<[Option<ContextRecord>]>);

impl Contexts {
    pub fn new() -> Self {
        Self((0..CategoryId::COUNT).map(|_| None).collect())
    }

    /// Replaces the record of a category.
    #[doc(alias = "SubmitContextRecord")]
    pub fn submit(&mut self, record: ContextRecord) -> Result {
        let index = record.category.index().ok_or(erpt::CATEGORY_NOT_FOUND)?;
        self.0[index] = Some(record);
        Ok(())
    }

    #[doc(alias = "ClearContext")]
    pub fn clear(&mut self, category: CategoryId) {
        if let Some(index) = category.index() {
            self.0[index] = None;
        }
    }

    /// Returns the records in the order of reports, where the last category is the first one.
    pub fn iter(&self) -> impl Iterator<Item = &ContextRecord> {
        self.0.iter().rev().flatten()
    }
}

/// Copies data of a client that is not in a slice.
pub(crate) fn copy_data(size: usize, copy: impl FnOnce(&mut [u8])) -> Result<Vec<u8>> {
    /// What clients have to leave free for small objects, which are not prepared for errors.
    const RESERVED_SIZE: usize = 0x2000;

    if size > MAX_DATA_SIZE {
        return Err(erpt::INVALID_ARGUMENT);
    }
    let mut data = Vec::new();
    if data.try_reserve_exact(size + RESERVED_SIZE).is_err() {
        return Err(erpt::OUT_OF_MEMORY);
    }
    data.resize(size, 0);
    data.shrink_to_fit();
    copy(&mut data);
    Ok(data)
}

#[cfg(test)]
mod tests {
    use std::vec;

    use super::*;

    fn entry(field: FieldEntry) -> ContextEntry {
        let mut entry = ContextEntry::new(CategoryId::TEST);
        entry.field_count = 1;
        entry.fields[0] = field;
        entry
    }

    fn array(id: FieldId, field_type: FieldType, start: u32, size: u32) -> ContextEntry {
        entry(FieldEntry::with_array(
            id,
            field_type,
            ArrayRange { start, size },
        ))
    }

    fn check(entry: &ContextEntry, data_size: usize) -> Result {
        ContextRecord::from_entry(entry, vec![0; data_size]).map(drop)
    }

    #[test]
    fn checks_entries() {
        let good = entry(FieldEntry::new(FieldId::TEST_U32, FieldValue::U32(1)));
        assert_eq!(check(&good, 0), Ok(()));
        assert_eq!(check(&good, MAX_DATA_SIZE), Ok(()));
        assert_eq!(check(&good, MAX_DATA_SIZE + 1), Err(erpt::INVALID_ARGUMENT));

        let mut bad = good;
        bad.field_count = 21;
        assert_eq!(check(&bad, 0), Err(erpt::INVALID_ARGUMENT));
        let mut bad = good;
        bad.category = CategoryId(999);
        assert_eq!(check(&bad, 0), Err(erpt::INVALID_ARGUMENT));
        let mut bad = good;
        bad.category = CategoryId::ERROR_INFO;
        assert_eq!(check(&bad, 0), Err(erpt::FIELD_CATEGORY_MISMATCH));

        let mut bad = good;
        bad.fields[0].id = FieldId(9999);
        assert_eq!(check(&bad, 0), Err(erpt::INVALID_ARGUMENT));
        let mut bad = good;
        bad.fields[0].field_type = FieldType(16);
        assert_eq!(check(&bad, 0), Err(erpt::INVALID_ARGUMENT));
        let mut bad = good;
        bad.fields[0].field_type = FieldType::U64;
        assert_eq!(check(&bad, 0), Err(erpt::FIELD_TYPE_MISMATCH));
    }

    #[test]
    fn checks_ranges() {
        let string = |start, size| array(FieldId::TEST_STRING, FieldType::STRING, start, size);
        assert_eq!(check(&string(4, 4), 8), Ok(()));
        assert_eq!(check(&string(8, 0), 8), Ok(()));
        for (start, size) in [(4, 5), (9, 0), (0, 9), (2, u32::MAX), (u32::MAX, 1)] {
            let result = check(&string(start, size), 8);
            assert_eq!(result, Err(erpt::INVALID_ARGUMENT), "{start} {size}");
        }
        let (limit, size) = (MAX_ARRAY_SIZE as u32, MAX_DATA_SIZE);
        assert_eq!(check(&string(0, limit), size), Ok(()));
        assert_eq!(
            check(&string(0, limit + 1), size),
            Err(erpt::INVALID_ARGUMENT)
        );

        let signed = array(FieldId::TEST_I8_ARRAY, FieldType::I8_ARRAY, 7, 2);
        assert_eq!(check(&signed, 8), Err(erpt::INVALID_ARGUMENT));
    }

    #[test]
    fn has_limits() {
        let mut record = ContextRecord::with_data_size(CategoryId::TEST, 4).unwrap();
        record.add_string(FieldId::TEST_STRING, b"abc").unwrap();
        let result = record.add_string(FieldId::TEST_STRING, b"de");
        assert_eq!(result, Err(erpt::OUT_OF_ARRAY_SPACE));
        record.add_bytes(FieldId::TEST_U8_ARRAY, b"d").unwrap();
        for i in 2..MAX_FIELDS {
            record.add(FieldId::TEST_U32, i as u32).unwrap();
        }
        let result = record.add(FieldId::TEST_U32, 0u32);
        assert_eq!(result, Err(erpt::OUT_OF_FIELD_SPACE));
        let result = record.add_bytes(FieldId::TEST_U8_ARRAY, b"too much");
        assert_eq!(result, Err(erpt::OUT_OF_FIELD_SPACE));

        assert_eq!(record.fields().len(), MAX_FIELDS);
        assert_eq!(record.array(&record.fields()[1]), Some(&b"d"[..]));
        assert_eq!(record.array(&record.fields()[2]), None);
    }
}
