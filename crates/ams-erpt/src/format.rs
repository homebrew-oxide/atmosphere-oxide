// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The format of reports, which is MessagePack.

use ams_results::{Result, erpt};

use crate::{ArrayRange, FieldEntry, FieldId, FieldType, FieldValue};

/// Where a report goes.
pub(crate) trait Output {
    fn write(&mut self, bytes: &[u8]) -> Result;
}

/// The first byte of a value.
///
/// <https://github.com/msgpack/msgpack/blob/master/spec.md#overview>
#[doc(alias = "ValueTypeTag")]
mod tag {
    pub const FIX_MAP: u8 = 0x80;
    pub const FIX_ARRAY: u8 = 0x90;
    pub const FIX_STR: u8 = 0xA0;
    pub const FALSE: u8 = 0xC2;
    pub const TRUE: u8 = 0xC3;
    pub const BIN8: u8 = 0xC4;
    pub const BIN16: u8 = 0xC5;
    pub const U8: u8 = 0xCC;
    pub const U16: u8 = 0xCD;
    pub const U32: u8 = 0xCE;
    pub const U64: u8 = 0xCF;
    pub const I8: u8 = 0xD0;
    pub const I16: u8 = 0xD1;
    pub const I32: u8 = 0xD2;
    pub const I64: u8 = 0xD3;
    pub const STR8: u8 = 0xD9;
    pub const STR16: u8 = 0xDA;
    pub const ARRAY16: u8 = 0xDC;
    pub const MAP16: u8 = 0xDE;
}

/// The server does not write longer strings, arrays and maps, although the format allows them.
const LENGTH_LIMIT: usize = 0x4000;

/// Writes the start of a report, which is a map from names to values.
#[doc(alias = "Begin")]
pub(crate) fn write_map_header(output: &mut dyn Output, field_count: usize) -> Result {
    match field_count {
        0..0x10 => output.write(&[tag::FIX_MAP | field_count as u8]),
        _ => write_length16(output, tag::MAP16, field_count),
    }
}

/// Writes a field with its name. `data` has the strings and arrays.
#[doc(alias = "AddField")]
pub(crate) fn write_field(output: &mut dyn Output, field: &FieldEntry, data: &[u8]) -> Result {
    write_name(output, field.id)?;
    if let Some(value) = field.value() {
        return write_value(output, value);
    }
    match field.field_type {
        FieldType::STRING => write_string(output, data),
        FieldType::U8_ARRAY => write_bytes(output, data),
        FieldType::U32_ARRAY => write_array(output, tag::U32, 4, data),
        FieldType::U64_ARRAY => write_array(output, tag::U64, 8, data),
        FieldType::I8_ARRAY => write_array(output, tag::I8, 1, data),
        FieldType::I32_ARRAY => write_array(output, tag::I32, 4, data),
        FieldType::I64_ARRAY => write_array(output, tag::I64, 8, data),
        _ => Err(erpt::INVALID_ARGUMENT),
    }
}

/// Writes bytes for a field of any type.
pub(crate) fn write_bytes_field(output: &mut dyn Output, id: FieldId, bytes: &[u8]) -> Result {
    let field = FieldEntry::with_array(id, FieldType::U8_ARRAY, ArrayRange::default());
    write_field(output, &field, bytes)
}

fn write_name(output: &mut dyn Output, id: FieldId) -> Result {
    let info = id.info().ok_or(erpt::INVALID_ARGUMENT)?;
    write_string(output, info.name.as_bytes())
}

/// Writes a string up to its first zero.
#[doc(alias = "AddStringValue")]
fn write_string(output: &mut dyn Output, text: &[u8]) -> Result {
    let length = text.iter().position(|&byte| byte == 0);
    let text = &text[..length.unwrap_or(text.len())];
    match text.len() {
        0..0x20 => output.write(&[tag::FIX_STR | text.len() as u8])?,
        0x20..0x100 => output.write(&[tag::STR8, text.len() as u8])?,
        _ => write_length16(output, tag::STR16, text.len())?,
    }
    output.write(text)
}

fn write_bytes(output: &mut dyn Output, bytes: &[u8]) -> Result {
    match bytes.len() {
        0..0x100 => output.write(&[tag::BIN8, bytes.len() as u8])?,
        _ => write_length16(output, tag::BIN16, bytes.len())?,
    }
    output.write(bytes)
}

/// Writes numbers that are in little endian. Every one of them has the tag.
#[doc(alias = "AddValueArray")]
fn write_array(output: &mut dyn Output, tag: u8, number_size: usize, data: &[u8]) -> Result {
    let numbers = data.chunks_exact(number_size);
    match numbers.len() {
        0..0x10 => output.write(&[tag::FIX_ARRAY | numbers.len() as u8])?,
        _ => write_length16(output, tag::ARRAY16, numbers.len())?,
    }
    for number in numbers {
        let mut bytes = [tag; 9];
        let bytes = &mut bytes[..=number_size];
        bytes[1..].copy_from_slice(number);
        bytes[1..].reverse();
        output.write(bytes)?;
    }
    Ok(())
}

/// Writes a value with its full size, even if a shorter form would do.
#[doc(alias = "AddValue")]
fn write_value(output: &mut dyn Output, value: FieldValue) -> Result {
    let mut write = |tag, bytes: &[u8]| {
        output.write(&[tag])?;
        output.write(bytes)
    };
    match value {
        FieldValue::Bool(false) => write(tag::FALSE, &[]),
        FieldValue::Bool(true) => write(tag::TRUE, &[]),
        FieldValue::U8(value) => write(tag::U8, &value.to_be_bytes()),
        FieldValue::U16(value) => write(tag::U16, &value.to_be_bytes()),
        FieldValue::U32(value) => write(tag::U32, &value.to_be_bytes()),
        FieldValue::U64(value) => write(tag::U64, &value.to_be_bytes()),
        FieldValue::I8(value) => write(tag::I8, &value.to_be_bytes()),
        FieldValue::I16(value) => write(tag::I16, &value.to_be_bytes()),
        FieldValue::I32(value) => write(tag::I32, &value.to_be_bytes()),
        FieldValue::I64(value) => write(tag::I64, &value.to_be_bytes()),
    }
}

fn write_length16(output: &mut dyn Output, tag: u8, length: usize) -> Result {
    if length >= LENGTH_LIMIT {
        return Err(erpt::FORMATTER_ERROR);
    }
    let [high, low] = (length as u16).to_be_bytes();
    output.write(&[tag, high, low])
}
