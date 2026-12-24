// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ops::Bound;

use ams_fs::try_buffer;
use ams_results::{Error, Result, settings};
use ams_settings::{SettingsItemKey, SettingsName};

use crate::data::{Data, Reader};
use crate::save_data::{FILE_SIZE, OpenFile};

const NAME_SEPARATOR: u8 = b'!';

/// What a value needs in memory besides its bytes. It is more than what it needs in the file, so all
/// values together always fit there.
#[doc(alias = "MapEntryBufferSize")]
const ENTRY_SIZE: usize = 0x78;

/// The memory that has to be free for the name of a value.
#[doc(alias = "MapKeyBufferSize")]
const NAME_BUFFER_SIZE: usize = 2 * (size_of::<SettingsName>() + size_of::<SettingsItemKey>());

const NAME_FAILED: Error = settings::SETTINGS_ITEM_KEY_ALLOCATION_FAILED;
const VALUE_FAILED: Error = settings::SETTINGS_ITEM_VALUE_ALLOCATION_FAILED;

/// A setting with its whole name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "KeyValueStoreItemForDebug")]
pub struct Item<'a> {
    /// The group and the key, with `!` in between.
    pub name: &'a [u8],
    pub value_type: u8,
    pub current_value: &'a [u8],
    pub default_value: &'a [u8],
}

#[doc(alias = "MapValue")]
pub(crate) struct Value {
    value_type: u8,
    default: Vec<u8>,
    /// Nothing if it is the default.
    current: Option<Vec<u8>>,
}

impl Value {
    pub(crate) fn current(&self) -> &[u8] {
        self.current.as_deref().unwrap_or(&self.default)
    }

    fn size(&self) -> usize {
        self.default.len() + self.current.as_ref().map_or(0, Vec::len)
    }
}

/// Which values go into a file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Selection {
    /// The current ones that differ from the default.
    Changes,
    Defaults,
}

/// All values by their whole names.
pub(crate) struct Map {
    values: BTreeMap<Vec<u8>, Value>,
    /// The memory for all values. Upstream gives them a heap of the size of the file.
    used_size: usize,
}

/// Returns the name that a setting has in the files.
#[doc(alias = "MakeMapKey")]
fn whole_name(name: &SettingsName, key: &SettingsItemKey) -> Vec<u8> {
    [name.as_bytes(), &[NAME_SEPARATOR], key.as_bytes()].concat()
}

fn copy(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut copy = try_buffer(bytes.len(), VALUE_FAILED)?;
    copy.copy_from_slice(bytes);
    Ok(copy)
}

impl Map {
    pub(crate) const fn new() -> Self {
        Self {
            values: BTreeMap::new(),
            used_size: 0,
        }
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::new();
    }

    pub(crate) fn len(&self) -> usize {
        self.values.len()
    }

    pub(crate) fn items(&self) -> impl Iterator<Item = Item<'_>> {
        self.values.iter().map(|(name, value)| Item {
            name,
            value_type: value.value_type,
            current_value: value.current(),
            default_value: &value.default,
        })
    }

    pub(crate) fn get(&self, name: &SettingsName, key: &SettingsItemKey) -> Result<&Value> {
        self.check_free(NAME_BUFFER_SIZE, NAME_FAILED)?;
        let value = self.values.get(&whole_name(name, key));
        value.ok_or(settings::SETTINGS_ITEM_NOT_FOUND)
    }

    /// Replaces a current value, or goes back to the default without a new one. Returns nothing if the
    /// value is the same as before.
    pub(crate) fn replace(
        &mut self,
        name: &SettingsName,
        key: &SettingsItemKey,
        new: Option<&[u8]>,
    ) -> Result<Option<Change>> {
        let value = self.get(name, key)?;
        let new = new.filter(|new| value.default != *new);
        if value.current.as_deref() == new {
            return Ok(None);
        }
        let new = match new {
            Some(new) => {
                self.check_free(new.len(), VALUE_FAILED)?;
                Some(copy(new)?)
            }
            None => None,
        };
        let name = whole_name(name, key);
        let old = self.set_current(&name, new);
        Ok(old.map(|current| Change { name, current }))
    }

    /// Goes back to the current value before [`replace`](Self::replace).
    pub(crate) fn undo(&mut self, change: Change) {
        self.set_current(&change.name, change.current);
    }

    /// Returns the current value before, or nothing if there is no such setting.
    fn set_current(&mut self, name: &[u8], new: Option<Vec<u8>>) -> Option<Option<Vec<u8>>> {
        let value = self.values.get_mut(name)?;
        self.used_size -= value.size();
        let old = core::mem::replace(&mut value.current, new);
        self.used_size += value.size();
        Some(old)
    }

    /// Makes all values the default.
    pub(crate) fn reset(&mut self) {
        for value in self.values.values_mut() {
            self.used_size -= value.size();
            value.current = None;
            self.used_size += value.size();
        }
    }

    /// Adds or replaces a setting.
    #[doc(alias = "GetMapValueOfKeyValueStoreItemForDebug")]
    pub(crate) fn add(&mut self, item: &Item<'_>) -> Result {
        self.check_free(item.default_value.len(), VALUE_FAILED)?;
        let default = copy(item.default_value)?;
        let current = match item.current_value == item.default_value {
            true => None,
            false => {
                let size = item.default_value.len() + item.current_value.len();
                self.check_free(size, VALUE_FAILED)?;
                Some(copy(item.current_value)?)
            }
        };
        let value = Value {
            value_type: item.value_type,
            default,
            current,
        };
        self.insert(item.name.to_vec(), value)
    }

    fn insert(&mut self, name: Vec<u8>, value: Value) -> Result {
        let size = name.len() + value.size();
        self.check_free(size + NAME_BUFFER_SIZE, NAME_FAILED)?;
        self.check_free(size + ENTRY_SIZE, VALUE_FAILED)?;
        self.used_size += size + ENTRY_SIZE;
        let name_size = name.len();
        if let Some(old) = self.values.insert(name, value) {
            self.used_size -= name_size + old.size() + ENTRY_SIZE;
        }
        Ok(())
    }

    fn check_free(&self, size: usize, error: Error) -> Result {
        match size <= FILE_SIZE - self.used_size {
            true => Ok(()),
            false => Err(error),
        }
    }

    /// Adds the settings of a file with their default values.
    #[doc(alias = "LoadKeyValueStoreMapDefault")]
    pub(crate) fn load_defaults(&mut self, data: &mut dyn Data) -> Result {
        self.load(data, |map, name, value_type, default| {
            let value = Value {
                value_type,
                default,
                current: None,
            };
            map.insert(name, value)
        })
    }

    /// Takes over the current values from a file. Settings that have no default do not count.
    #[doc(alias = "LoadKeyValueStoreMapCurrent")]
    pub(crate) fn load_changes(&mut self, data: &mut dyn Data) -> Result {
        self.load(data, |map, name, _, current| {
            if let Some(value) = map.values.get(&name) {
                let is_default = value.default == current;
                map.set_current(&name, (!is_default).then_some(current));
            }
            Ok(())
        })
    }

    #[doc(alias = "LoadKeyValueStoreMapEntries")]
    fn load(
        &mut self,
        data: &mut dyn Data,
        mut add: impl FnMut(&mut Self, Vec<u8>, u8, Vec<u8>) -> Result,
    ) -> Result {
        let mut reader = Reader::new(data);
        let total_size = reader.read_u32()?;
        while reader.offset < total_size.into() {
            let name_size = reader.read_u32()? as usize;
            self.check_free(name_size + NAME_BUFFER_SIZE, NAME_FAILED)?;
            let mut name = reader.read_bytes(name_size, NAME_FAILED)?;
            name.pop();
            if let Some(end) = name.iter().position(|&byte| byte == 0) {
                name.truncate(end);
            }

            let value_type = reader.read_u8()?;
            let value_size = reader.read_u32()? as usize;
            self.check_free(name_size + value_size, VALUE_FAILED)?;
            let value = reader.read_bytes(value_size, VALUE_FAILED)?;
            add(self, name, value_type, value)?;
        }
        Ok(())
    }

    /// Writes values to a file that has the full size.
    #[doc(alias = "SaveKeyValueStoreMap")]
    pub(crate) fn save(&self, file: &mut OpenFile, selection: Selection) {
        let mut offset = size_of::<u32>();
        let mut write = |bytes: &[u8]| {
            file.write(offset, bytes);
            offset += bytes.len();
        };
        for (name, value) in &self.values {
            let bytes = match selection {
                Selection::Defaults => Some(&value.default),
                Selection::Changes => value.current.as_ref(),
            };
            if let Some(bytes) = bytes {
                write(&(name.len() as u32 + 1).to_le_bytes());
                write(name);
                write(&[0, value.value_type]);
                write(&(bytes.len() as u32).to_le_bytes());
                write(bytes);
            }
        }
        file.write(0, &(offset as u32).to_le_bytes());
    }

    /// Returns the first name in a group.
    pub(crate) fn first_name(&self, group: &SettingsName) -> Result<&[u8]> {
        self.check_free(NAME_BUFFER_SIZE, NAME_FAILED)?;
        let prefix = [group.as_bytes(), &[NAME_SEPARATOR]].concat();
        let (name, _) = self
            .values
            .range(prefix.clone()..)
            .next()
            .filter(|(name, _)| name.starts_with(&prefix))
            .ok_or(settings::SETTINGS_ITEM_NOT_FOUND)?;
        Ok(name)
    }

    /// Returns the name after another one if both start with the same `prefix_size` bytes.
    pub(crate) fn next_name(&self, name: &[u8], prefix_size: usize) -> Result<&[u8]> {
        self.check_free(NAME_BUFFER_SIZE, NAME_FAILED)?;
        let range = (Bound::Included(name), Bound::Unbounded);
        let mut names = self.values.range::<[u8], _>(range).map(|(name, _)| name);
        if names.next().is_none_or(|current| current != name) {
            return Err(settings::NOT_FOUND_SETTINGS_ITEM_KEY_ITERATOR);
        }
        let next = names
            .next()
            .filter(|next| next.starts_with(&name[..prefix_size]));
        next.map(Vec::as_slice).ok_or(settings::STOP_ITERATION)
    }
}

/// A current value that was replaced.
pub(crate) struct Change {
    name: Vec<u8>,
    current: Option<Vec<u8>>,
}
