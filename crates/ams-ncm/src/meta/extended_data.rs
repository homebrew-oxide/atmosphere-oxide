// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Extended data of patches, which describe the differences between their versions.

use ams_ncm_types::{ContentId, ContentMetaKey, ContentType, PatchId, open_enums};
use ams_results::{Result, ncm};
use bytemuck::{Pod, Zeroable};

use super::{Digest, PackagedContentInfo};
use crate::ContentInfo;

open_enums! {
    /// How a content gets its new version.
    pub struct UpdateType(u8) {
        APPLY_AS_DELTA = 0,
        OVERWRITE = 1,
        CREATE = 2,
    }
}

/// Where a piece of a difference is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FragmentIndicator {
    pub content_info_index: u16,
    pub fragment_index: u16,
}

/// All pieces of the difference between two versions of a content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FragmentSet {
    pub source_content_id: ContentId,
    pub destination_content_id: ContentId,
    source_size_low: u32,
    source_size_high: u16,
    destination_size_high: u16,
    destination_size_low: u32,
    pub fragment_count: u16,
    pub target_content_type: ContentType,
    pub update_type: UpdateType,
    reserved: [u8; 4],
}

impl FragmentSet {
    pub const fn source_size(&self) -> i64 {
        (self.source_size_high as i64) << 32 | self.source_size_low as i64
    }

    pub const fn destination_size(&self) -> i64 {
        (self.destination_size_high as i64) << 32 | self.destination_size_low as i64
    }

    /// Sets the size. Its upper 16 bits get lost.
    pub const fn set_source_size(&mut self, size: i64) {
        self.source_size_low = size as u32;
        self.source_size_high = (size >> 32) as u16;
    }

    /// Sets the size. Its upper 16 bits get lost.
    pub const fn set_destination_size(&mut self, size: i64) {
        self.destination_size_low = size as u32;
        self.destination_size_high = (size >> 32) as u16;
    }
}

/// The start of the extended data of a delta.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct DeltaMetaExtendedDataHeader {
    pub source_id: PatchId,
    pub destination_id: PatchId,
    pub source_version: u32,
    pub destination_version: u32,
    pub fragment_set_count: u16,
    #[doc(hidden)]
    pub reserved: [u8; 6],
}

/// The start of the extended data of a patch. The lists follow in the order of the counts, and then
/// the fragment indicators.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct PatchMetaExtendedDataHeader {
    pub history_count: u32,
    pub delta_history_count: u32,
    pub delta_count: u32,
    pub fragment_set_count: u32,
    pub history_content_total_count: u32,
    pub delta_content_total_count: u32,
    #[doc(hidden)]
    pub reserved: [u8; 4],
}

/// An earlier version.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct PatchHistoryHeader {
    pub key: ContentMetaKey,
    pub digest: Digest,
    pub content_count: u16,
    #[doc(hidden)]
    pub reserved: [u8; 6],
}

/// The size of an earlier difference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct PatchDeltaHistory {
    pub source_id: PatchId,
    pub destination_id: PatchId,
    pub source_version: u32,
    pub destination_version: u32,
    pub download_size: u64,
    #[doc(hidden)]
    pub reserved: [u8; 8],
}

/// The difference between two versions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct PatchDeltaHeader {
    pub delta: DeltaMetaExtendedDataHeader,
    pub content_count: u16,
    #[doc(hidden)]
    pub reserved: [u8; 6],
}

const _: () = {
    assert!(size_of::<FragmentIndicator>() == 4);
    assert!(size_of::<FragmentSet>() == 0x34);
    assert!(size_of::<DeltaMetaExtendedDataHeader>() == 0x20);
    assert!(size_of::<PatchMetaExtendedDataHeader>() == 0x1C);
    assert!(size_of::<PatchHistoryHeader>() == 0x38);
    assert!(size_of::<PatchDeltaHistory>() == 0x28);
    assert!(size_of::<PatchDeltaHeader>() == 0x28);
};

/// Extended data in memory or in a file.
pub trait ExtendedDataSource {
    /// Fills the buffer, or fails when the data are too short.
    fn read(&mut self, offset: u64, buffer: &mut [u8]) -> Result;
}

impl ExtendedDataSource for &[u8] {
    fn read(&mut self, offset: u64, buffer: &mut [u8]) -> Result {
        let data = usize::try_from(offset)
            .ok()
            .and_then(|offset| self.get(offset..)?.get(..buffer.len()))
            .ok_or(ncm::MAPPER_INVALID_ARGUMENT)?;
        buffer.copy_from_slice(data);
        Ok(())
    }
}

/// How many entries all items before `index` have together.
#[derive(Clone, Copy, Debug, Default)]
struct PrecedingCount {
    index: u32,
    count: u64,
}

/// Reads the extended data of a patch.
#[doc(alias(
    "PatchMetaExtendedDataAccessor",
    "PatchMetaExtendedDataReaderWriterBase"
))]
#[derive(Debug)]
pub struct PatchMetaExtendedDataReader<S> {
    source: S,
    header: PatchMetaExtendedDataHeader,
    history_contents: PrecedingCount,
    delta_contents: PrecedingCount,
    fragment_sets: PrecedingCount,
    fragments: PrecedingCount,
}

const fn list_size<T>(count: u32) -> u64 {
    count as u64 * size_of::<T>() as u64
}

fn check_index(index: u32, count: u32) -> Result {
    if index >= count {
        return Err(ncm::INVALID_OFFSET);
    }
    Ok(())
}

impl<S: ExtendedDataSource> PatchMetaExtendedDataReader<S> {
    pub fn new(mut source: S) -> Result<Self> {
        let mut header = PatchMetaExtendedDataHeader::zeroed();
        source.read(0, bytemuck::bytes_of_mut(&mut header))?;
        Ok(Self {
            source,
            header,
            history_contents: PrecedingCount::default(),
            delta_contents: PrecedingCount::default(),
            fragment_sets: PrecedingCount::default(),
            fragments: PrecedingCount::default(),
        })
    }

    pub const fn header(&self) -> &PatchMetaExtendedDataHeader {
        &self.header
    }

    fn read<T: Pod>(&mut self, start: u64, index: u64) -> Result<T> {
        let mut value = T::zeroed();
        let offset = start + index * size_of::<T>() as u64;
        self.source
            .read(offset, bytemuck::bytes_of_mut(&mut value))?;
        Ok(value)
    }

    const fn histories_offset() -> u64 {
        size_of::<PatchMetaExtendedDataHeader>() as u64
    }

    const fn delta_histories_offset(&self) -> u64 {
        Self::histories_offset() + list_size::<PatchHistoryHeader>(self.header.history_count)
    }

    const fn deltas_offset(&self) -> u64 {
        self.delta_histories_offset()
            + list_size::<PatchDeltaHistory>(self.header.delta_history_count)
    }

    const fn fragment_sets_offset(&self) -> u64 {
        self.deltas_offset() + list_size::<PatchDeltaHeader>(self.header.delta_count)
    }

    const fn history_contents_offset(&self) -> u64 {
        self.fragment_sets_offset() + list_size::<FragmentSet>(self.header.fragment_set_count)
    }

    const fn delta_contents_offset(&self) -> u64 {
        self.history_contents_offset()
            + list_size::<ContentInfo>(self.header.history_content_total_count)
    }

    const fn fragments_offset(&self) -> u64 {
        self.delta_contents_offset()
            + list_size::<PackagedContentInfo>(self.header.delta_content_total_count)
    }

    /// Sums up the counts of the items before `index`. It remembers the last result, because
    /// readers go through one item after the other.
    fn preceding(
        &mut self,
        index: u32,
        cache: fn(&mut Self) -> &mut PrecedingCount,
        count: fn(&mut Self, u32) -> Result<u16>,
    ) -> Result<u64> {
        let mut preceding = *cache(self);
        if preceding.index > index {
            preceding = PrecedingCount::default();
        }
        while preceding.index < index {
            preceding.count += u64::from(count(self, preceding.index)?);
            preceding.index += 1;
        }
        *cache(self) = preceding;
        Ok(preceding.count)
    }

    #[doc(alias = "GetPatchHistoryHeader")]
    pub fn history_header(&mut self, index: u32) -> Result<PatchHistoryHeader> {
        check_index(index, self.header.history_count)?;
        self.read(Self::histories_offset(), index.into())
    }

    #[doc(alias = "GetPatchDeltaHistory")]
    pub fn delta_history(&mut self, index: u32) -> Result<PatchDeltaHistory> {
        check_index(index, self.header.delta_history_count)?;
        self.read(self.delta_histories_offset(), index.into())
    }

    #[doc(alias = "GetPatchDeltaHeader")]
    pub fn delta_header(&mut self, index: u32) -> Result<PatchDeltaHeader> {
        check_index(index, self.header.delta_count)?;
        self.read(self.deltas_offset(), index.into())
    }

    #[doc(alias = "GetPatchHistoryContentInfo")]
    pub fn history_content_info(&mut self, history: u32, index: u32) -> Result<ContentInfo> {
        check_index(index, self.history_header(history)?.content_count.into())?;
        let preceding = self.preceding(
            history,
            |reader| &mut reader.history_contents,
            |reader, index| Ok(reader.history_header(index)?.content_count),
        )?;
        self.read(self.history_contents_offset(), preceding + u64::from(index))
    }

    #[doc(alias("GetPatchDeltaContentInfo", "GetPatchDeltaPackagedContentInfo"))]
    pub fn delta_content_info(&mut self, delta: u32, index: u32) -> Result<PackagedContentInfo> {
        check_index(index, self.delta_header(delta)?.content_count.into())?;
        let preceding = self.preceding(
            delta,
            |reader| &mut reader.delta_contents,
            |reader, index| Ok(reader.delta_header(index)?.content_count),
        )?;
        self.read(self.delta_contents_offset(), preceding + u64::from(index))
    }

    /// Returns the index of a fragment set among those of all deltas.
    fn fragment_set_index(&mut self, delta: u32, index: u32) -> Result<u32> {
        let count = self.delta_header(delta)?.delta.fragment_set_count;
        check_index(index, count.into())?;
        let preceding = self.preceding(
            delta,
            |reader| &mut reader.fragment_sets,
            |reader, index| Ok(reader.delta_header(index)?.delta.fragment_set_count),
        )?;
        u32::try_from(preceding + u64::from(index)).map_err(|_| ncm::INVALID_OFFSET)
    }

    #[doc(alias = "GetFragmentSetDirectly")]
    fn fragment_set_at(&mut self, index: u32) -> Result<FragmentSet> {
        check_index(index, self.header.fragment_set_count)?;
        self.read(self.fragment_sets_offset(), index.into())
    }

    pub fn fragment_set(&mut self, delta: u32, index: u32) -> Result<FragmentSet> {
        let index = self.fragment_set_index(delta, index)?;
        self.fragment_set_at(index)
    }

    pub fn fragment_indicator(
        &mut self,
        delta: u32,
        fragment_set: u32,
        index: u32,
    ) -> Result<FragmentIndicator> {
        let fragment_set = self.fragment_set_index(delta, fragment_set)?;
        check_index(
            index,
            self.fragment_set_at(fragment_set)?.fragment_count.into(),
        )?;
        let preceding = self.preceding(
            fragment_set,
            |reader| &mut reader.fragments,
            |reader, index| Ok(reader.fragment_set_at(index)?.fragment_count),
        )?;
        self.read(self.fragments_offset(), preceding + u64::from(index))
    }

    pub fn find_fragment_indicator(
        &mut self,
        delta: u32,
        fragment_set: u32,
        fragment_index: u16,
    ) -> Result<FragmentIndicator> {
        for index in 0..self
            .fragment_set(delta, fragment_set)?
            .fragment_count
            .into()
        {
            let indicator = self.fragment_indicator(delta, fragment_set, index)?;
            if indicator.fragment_index == fragment_index {
                return Ok(indicator);
            }
        }
        Err(ncm::FRAGMENT_INDICATOR_NOT_FOUND)
    }

    /// Returns the index of the difference between two versions. If `source_version` is zero, the
    /// first difference to `destination_version` counts.
    #[doc(alias = "FindDeltaIndex")]
    pub fn find_delta(&mut self, source_version: u32, destination_version: u32) -> Result<u32> {
        for index in 0..self.header.delta_count {
            let delta = self.delta_header(index)?.delta;
            if (source_version == 0 || delta.source_version == source_version)
                && delta.destination_version == destination_version
            {
                return Ok(index);
            }
        }
        Err(ncm::DELTA_NOT_FOUND)
    }
}
