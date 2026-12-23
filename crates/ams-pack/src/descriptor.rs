// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The JSON description of a program.

use serde_json::{Map, Value};

use crate::{Error, Result};

#[derive(Debug)]
pub struct Descriptor(pub(crate) Map<String, Value>);

impl Descriptor {
    pub fn parse(json: &[u8]) -> Result<Self> {
        match serde_json::from_slice(json) {
            Ok(Value::Object(object)) => Ok(Self(object)),
            Ok(_) => Err(Error::new("the description is not an object")),
            Err(error) => Err(Error::new(format!("the description is not JSON: {error}"))),
        }
    }
}

pub(crate) fn field<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a Value> {
    object
        .get(key)
        .ok_or_else(|| Error::new(format!("the description has no `{key}`")))
}

/// A number, or a string with a hexadecimal number.
pub(crate) fn number(value: &Value) -> Result<u64> {
    let parsed = match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => {
            let digits = text
                .strip_prefix("0x")
                .or_else(|| text.strip_prefix("0X"))
                .unwrap_or(text);
            u64::from_str_radix(digits, 16).ok()
        }
        _ => None,
    };
    parsed.ok_or_else(|| Error::new(format!("`{value}` is not a number")))
}

/// A number that is at most `max`.
pub(crate) fn bounded(object: &Map<String, Value>, key: &str, max: u64) -> Result<u64> {
    let value = number(field(object, key)?)?;
    if value > max {
        return Err(Error::new(format!("`{key}` is larger than {max}")));
    }
    Ok(value)
}

pub(crate) fn boolean(object: &Map<String, Value>, key: &str) -> Result<bool> {
    field(object, key)?
        .as_bool()
        .ok_or_else(|| Error::new(format!("`{key}` is not true or false")))
}

/// A boolean that may be left out.
pub(crate) fn flag(object: &Map<String, Value>, key: &str, default: bool) -> Result<bool> {
    if object.contains_key(key) {
        boolean(object, key)
    } else {
        Ok(default)
    }
}

pub(crate) fn text<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    field(object, key)?
        .as_str()
        .ok_or_else(|| Error::new(format!("`{key}` is not a string")))
}

pub(crate) fn object(value: &Value) -> Result<&Map<String, Value>> {
    value
        .as_object()
        .ok_or_else(|| Error::new(format!("`{value}` is not an object")))
}

pub(crate) fn array(value: &Value) -> Result<&[Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| Error::new(format!("`{value}` is not a list")))
}
