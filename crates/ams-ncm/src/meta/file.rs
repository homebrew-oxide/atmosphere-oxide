// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Content metas in the content files that have them.

use alloc::vec::Vec;

use ams_fs::{
    ContentAttributes, DirectoryEntry, FileSystem, OpenDirectoryMode, OpenMode, PathBuf, try_buffer,
};
use ams_results::{Result, fs, ncm};
use bytemuck::Zeroable;

use super::{
    FirmwareVariationId, PackagedContentMetaHeader, PackagedContentMetaReader,
    SystemUpdateMetaExtendedDataReader,
};
use crate::{ContentMetaInfo, Path, Platform, files};

/// How much of a content meta is needed.
#[doc(alias = "ReadContentMetaPathFunction")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetaPart {
    #[doc(alias = "ReadContentMetaPathAlongWithExtendedDataAndDigest")]
    All,
    #[doc(alias = "ReadContentMetaPathWithoutExtendedDataOrDigest")]
    WithoutExtendedData,
}

/// Returns the path of the content meta among the files of a content.
#[doc(alias = "IsContentMetaFileName")]
pub(crate) fn find_meta_file(file_system: &dyn FileSystem) -> Result<PathBuf> {
    let directory = file_system.open_directory(ams_fs::Path::ROOT, OpenDirectoryMode::FILE)?;
    let mut entry = DirectoryEntry::zeroed();
    while directory.read(core::slice::from_mut(&mut entry))? != 0 {
        if entry.name().ends_with(b".cnmt") {
            let mut path = ams_fs::Path::ROOT.to_buf()?;
            path.append_child(entry.name())?;
            return Ok(path);
        }
    }
    Err(ncm::CONTENT_META_NOT_FOUND)
}

/// Reads the content meta in the content at a path.
pub fn read_content_meta(
    platform: &dyn Platform,
    path: &Path,
    attributes: ContentAttributes,
    part: MetaPart,
) -> Result<Vec<u8>> {
    let file_system = platform.open_content_meta(path, attributes)?;
    let path = find_meta_file(&file_system)?;
    let file = file_system.open_file(path.as_path(), OpenMode::READ)?;
    let file_size =
        usize::try_from(file.size()?).map_err(|_| ncm::INVALID_CONTENT_META_FILE_SIZE)?;

    let size = match part {
        MetaPart::All => file_size,
        MetaPart::WithoutExtendedData => {
            let mut header = PackagedContentMetaHeader::zeroed();
            let buffer = bytemuck::bytes_of_mut(&mut header);
            if file_size < buffer.len() {
                return Err(ncm::INVALID_CONTENT_META_FILE_SIZE);
            }
            files::read_exact(&*file, 0, buffer)?;
            header.extended_data_offset()
        }
    };
    if size > file_size {
        return Err(fs::OUT_OF_RANGE);
    }
    let mut data = try_buffer(size, ncm::ALLOCATION_FAILED)?;
    files::read_exact(&*file, 0, &mut data)?;
    Ok(data)
}

/// Reads the content meta in the content at a path, and finds out which attributes this needs.
#[doc(alias = "TryReadContentMetaPath")]
pub fn try_read_content_meta(
    platform: &dyn Platform,
    path: &Path,
    part: MetaPart,
) -> Result<(Vec<u8>, ContentAttributes)> {
    let attributes = ContentAttributes::empty();
    match read_content_meta(platform, path, attributes, part) {
        Err(fs::NCA_HEADER_SIGNATURE1_VERIFICATION_FAILED) => {
            let attributes = ContentAttributes::ALL;
            read_content_meta(platform, path, attributes, part).map(|data| (data, attributes))
        }
        result => result.map(|data| (data, attributes)),
    }
}

/// Returns what the system update at a path installs on a kind of console.
#[doc(alias = "ReadVariationContentMetaInfoList")]
pub fn read_variation_content_metas(
    platform: &dyn Platform,
    path: &Path,
    attributes: ContentAttributes,
    variation: FirmwareVariationId,
) -> Result<Vec<ContentMetaInfo>> {
    let data = read_content_meta(platform, path, attributes, MetaPart::All)?;
    let reader = PackagedContentMetaReader::new(&data)?;
    let base = || collect(reader.content_metas());
    if reader.extended_data_size() == 0 {
        return base();
    }

    let extended_data = SystemUpdateMetaExtendedDataReader::new(reader.extended_data()?)?;
    let mut all_refer_to_base = true;
    for index in 0..extended_data.variation_count() {
        let refers_to_base = extended_data.refers_to_base(index)?;
        if extended_data.variation_id(index)? != variation {
            all_refer_to_base &= refers_to_base;
        } else if refers_to_base {
            return base();
        } else {
            return collect(extended_data.content_metas(index)?);
        }
    }
    if !all_refer_to_base {
        return Err(ncm::INVALID_FIRMWARE_VARIATION);
    }
    base()
}

fn collect(infos: impl ExactSizeIterator<Item = ContentMetaInfo>) -> Result<Vec<ContentMetaInfo>> {
    let mut list = Vec::new();
    list.try_reserve_exact(infos.len())
        .map_err(|_| ncm::ALLOCATION_FAILED)?;
    list.extend(infos);
    Ok(list)
}
