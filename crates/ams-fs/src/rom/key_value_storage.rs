// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::marker::PhantomData;

use ams_results::{Error, Result, fs};
use bytemuck::Pod;

use super::path_tool::{EntryName, MAX_PATH_LENGTH};
use crate::Storage;

/// Marks the end of a list. All other positions are offsets in the storage of the elements.
pub(super) const INVALID_POSITION: u32 = u32::MAX;

/// The error for lists without an end and for names that no path can have.
///
/// Upstream trusts the tables of an image. It would never come back from such a list, and would
/// write the name past the end of its buffer.
pub(super) const DAMAGED: Error = fs::INVALID_ROM_KEY_VALUE_LIST_ELEMENT_INDEX;

/// What an element is found by.
#[derive(Clone, Copy, Debug)]
pub(super) struct EntryKey<'a> {
    /// The position of the directory that has the entry.
    pub(super) parent: u32,
    pub(super) name: EntryName<'a>,
}

impl EntryKey<'_> {
    fn hash(&self) -> u32 {
        let name = self.name.as_bytes();
        name.iter().fold(self.parent ^ 123_456_789, |hash, &byte| {
            hash.rotate_right(5) ^ u32::from(byte)
        })
    }
}

/// An element of a table. Its name follows it in the storage.
#[derive(Clone, Copy, Debug)]
struct Element<V> {
    parent: u32,
    value: V,
    /// The next element with the same bucket.
    next: u32,
    name_size: u32,
}

impl<V: Pod> Element<V> {
    const VALUE_END: usize = size_of::<u32>() + size_of::<V>();
    const SIZE: usize = Self::VALUE_END + 2 * size_of::<u32>();

    fn from_bytes(bytes: &[u8]) -> Self {
        Self {
            parent: bytemuck::pod_read_unaligned(&bytes[..4]),
            value: bytemuck::pod_read_unaligned(&bytes[4..Self::VALUE_END]),
            next: bytemuck::pod_read_unaligned(&bytes[Self::VALUE_END..Self::VALUE_END + 4]),
            name_size: bytemuck::pod_read_unaligned(&bytes[Self::VALUE_END + 4..Self::SIZE]),
        }
    }

    fn write_to(&self, bytes: &mut [u8]) {
        bytes[..4].copy_from_slice(bytemuck::bytes_of(&self.parent));
        bytes[4..Self::VALUE_END].copy_from_slice(bytemuck::bytes_of(&self.value));
        bytes[Self::VALUE_END..Self::VALUE_END + 4].copy_from_slice(bytemuck::bytes_of(&self.next));
        bytes[Self::VALUE_END + 4..Self::SIZE].copy_from_slice(bytemuck::bytes_of(&self.name_size));
    }
}

/// The size of the largest element.
const MAX_ELEMENT_SIZE: usize = 0x20;

/// A hash table in two storages.
///
/// The first one has the position of the first element for every bucket, the second one has the
/// elements. Elements with the same bucket are a list.
#[doc(alias("KeyValueRomStorageTemplate", "EntryMapTable"))]
#[derive(Debug)]
pub(super) struct KeyValueStorage<S, V> {
    buckets: S,
    elements: S,
    bucket_count: i64,
    /// Where the next new element goes.
    total_entry_size: i64,
    value: PhantomData<V>,
}

impl<S: Storage, V: Pod> KeyValueStorage<S, V> {
    #[doc(alias = "QueryBucketStorageSize")]
    pub(super) const fn bucket_storage_size(count: u32) -> i64 {
        count as i64 * size_of::<u32>() as i64
    }

    #[doc(alias = "QueryEntrySize")]
    pub(super) const fn entry_size(name_size: u32) -> i64 {
        (Element::<V>::SIZE as u64 + name_size as u64).next_multiple_of(4) as i64
    }

    #[doc(alias = "QueryBucketCount")]
    const fn bucket_count(size: i64) -> i64 {
        size / size_of::<u32>() as i64
    }

    /// Makes all buckets empty.
    pub(super) fn format(buckets: &S) -> Result {
        for bucket in 0..Self::bucket_count(buckets.size()?) {
            let position = INVALID_POSITION.to_le_bytes();
            buckets.write(bucket * size_of::<u32>() as i64, &position)?;
        }
        Ok(())
    }

    pub(super) fn new(buckets: S, elements: S) -> Result<Self> {
        Ok(Self {
            bucket_count: Self::bucket_count(buckets.size()?),
            buckets,
            elements,
            total_entry_size: 0,
            value: PhantomData,
        })
    }

    pub(super) fn total_entry_size(&self) -> i64 {
        self.total_entry_size
    }

    /// The number of elements that fit, which no list can be longer than.
    pub(super) fn max_element_count(&self) -> Result<i64> {
        Ok(self.elements.size()? / Element::<V>::SIZE as i64)
    }

    /// Adds an element and returns its position.
    #[doc(alias = "AddInternal")]
    pub(super) fn add(&mut self, key: EntryKey<'_>, value: V) -> Result<u32> {
        match self.get(key) {
            Ok(_) => return Err(fs::DBM_ALREADY_EXISTS),
            Err(error) if error.code() == fs::DBM_KEY_NOT_FOUND => {}
            Err(error) => return Err(error),
        }

        let name = key.name.as_bytes();
        let position = self.allocate(name.len() as u32)?;

        let bucket = self.bucket_offset(key)?;
        let next = self.read_bucket(bucket)?;
        self.buckets.write(bucket, bytemuck::bytes_of(&position))?;

        let element = Element {
            parent: key.parent,
            value,
            next,
            name_size: name.len() as u32,
        };
        self.write_element(position, &element)?;
        self.elements
            .write(i64::from(position) + Element::<V>::SIZE as i64, name)?;
        Ok(position)
    }

    /// Returns the position and the value of an element.
    #[doc(alias("GetInternal", "FindInternal"))]
    pub(super) fn get(&self, key: EntryKey<'_>) -> Result<(u32, V)> {
        let mut position = self.read_bucket(self.bucket_offset(key)?)?;
        let mut name = [0; MAX_PATH_LENGTH];
        for _ in 0..=self.max_element_count()? {
            if position == INVALID_POSITION {
                return Err(fs::DBM_KEY_NOT_FOUND);
            }
            let (element, name) = self.read_named_element(position, &mut name)?;
            if element.parent == key.parent && name == key.name.as_bytes() {
                return Ok((position, element.value));
            }
            position = element.next;
        }
        Err(DAMAGED)
    }

    /// Returns the parent and the value of an element.
    #[doc(alias = "GetByPosition")]
    pub(super) fn get_by_position(&self, position: u32) -> Result<(u32, V)> {
        let element = self.read_element(position)?;
        Ok((element.parent, element.value))
    }

    /// Returns the name and the value of an element.
    pub(super) fn get_named_by_position<'n>(
        &self,
        position: u32,
        name: &'n mut [u8; MAX_PATH_LENGTH],
    ) -> Result<(&'n [u8], V)> {
        let (element, name) = self.read_named_element(position, name)?;
        Ok((name, element.value))
    }

    pub(super) fn set_by_position(&self, position: u32, value: V) -> Result {
        let mut element = self.read_element(position)?;
        element.value = value;
        self.write_element(position, &element)
    }

    /// Puts an element at the end of the list that starts with `first`.
    ///
    /// `next` returns the part of the value with the next element of that list.
    pub(super) fn append(&self, first: u32, new: u32, next: impl Fn(&mut V) -> &mut u32) -> Result {
        let mut position = first;
        for _ in 0..self.max_element_count()? {
            let mut element = self.read_element(position)?;
            let next = next(&mut element.value);
            if *next == INVALID_POSITION {
                *next = new;
                return self.write_element(position, &element);
            }
            position = *next;
        }
        Err(DAMAGED)
    }

    fn allocate(&mut self, name_size: u32) -> Result<u32> {
        let end = self.total_entry_size + Element::<V>::SIZE as i64 + i64::from(name_size);
        if end > self.elements.size()? {
            return Err(fs::DBM_KEY_FULL);
        }
        let position = self.total_entry_size as u32;
        self.total_entry_size += Self::entry_size(name_size);
        Ok(position)
    }

    fn bucket_offset(&self, key: EntryKey<'_>) -> Result<i64> {
        let bucket = i64::from(key.hash()).checked_rem(self.bucket_count);
        Ok(bucket.ok_or(fs::OUT_OF_RANGE)? * size_of::<u32>() as i64)
    }

    fn read_bucket(&self, offset: i64) -> Result<u32> {
        let mut position = 0;
        self.buckets
            .read(offset, bytemuck::bytes_of_mut(&mut position))?;
        Ok(position)
    }

    fn read_element(&self, position: u32) -> Result<Element<V>> {
        let mut bytes = [0; MAX_ELEMENT_SIZE];
        let bytes = &mut bytes[..Element::<V>::SIZE];
        self.elements.read(position.into(), bytes)?;
        Ok(Element::from_bytes(bytes))
    }

    fn read_named_element<'n>(
        &self,
        position: u32,
        name: &'n mut [u8; MAX_PATH_LENGTH],
    ) -> Result<(Element<V>, &'n [u8])> {
        let element = self.read_element(position)?;
        let offset = i64::from(position) + Element::<V>::SIZE as i64;
        if offset + i64::from(element.name_size) > self.elements.size()? {
            return Err(fs::OUT_OF_RANGE);
        }
        let name = name.get_mut(..element.name_size as usize).ok_or(DAMAGED)?;
        if !name.is_empty() {
            self.elements.read(offset, name)?;
        }
        Ok((element, name))
    }

    fn write_element(&self, position: u32, element: &Element<V>) -> Result {
        let mut bytes = [0; MAX_ELEMENT_SIZE];
        let bytes = &mut bytes[..Element::<V>::SIZE];
        element.write_to(bytes);
        self.elements.write(position.into(), bytes)
    }
}
