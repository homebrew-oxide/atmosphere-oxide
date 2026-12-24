// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Databases from the content metas that are in files.

use alloc::vec::Vec;

use ams_fs::{ContentAttributes, DirectoryEntry, OpenDirectoryMode, Path};
use ams_ncm_types::{ApplicationId, ContentId, ContentMetaKey, ContentMetaType, ContentType};
use ams_results::{Result, ncm};
use bytemuck::Zeroable;

use crate::meta::{MetaPart, PackagedContentMetaReader, try_read_content_meta};
use crate::{ContentInfo, ContentMetaDatabase, ContentRoot, ContentStorage, Platform};

const META_EXTENSION: &[u8] = b".cnmt.nca";

/// Fills a database again from the contents that are there.
#[derive(Clone, Copy)]
pub struct ContentMetaDatabaseBuilder<'a> {
    database: &'a dyn ContentMetaDatabase,
    platform: &'a dyn Platform,
}

impl<'a> ContentMetaDatabaseBuilder<'a> {
    pub const fn new(database: &'a dyn ContentMetaDatabase, platform: &'a dyn Platform) -> Self {
        Self { database, platform }
    }

    /// Adds the content meta of a package. `meta_info` describes the content that has it.
    #[doc(alias = "BuildFromPackageContentMeta")]
    pub fn add_package_content_meta(&self, data: &[u8], meta_info: &ContentInfo) -> Result {
        let reader = PackagedContentMetaReader::new(data)?;
        let meta = reader.to_content_meta(meta_info)?;
        self.database.set(reader.key(), &meta)
    }

    /// Adds everything in a storage. Skips contents that are no content metas or are damaged.
    pub fn build_from_storage(&self, storage: &dyn ContentStorage) -> Result {
        let total = storage.content_count()?;
        let mut ids = [ContentId::INVALID; 0x40];
        let mut offset = 0;
        while offset < total {
            let count = storage.list_content_id(&mut ids, offset)?;
            if count == 0 {
                // The total also counts files that are no contents.
                break;
            }
            for id in &ids[..count] {
                let path = storage.path(*id)?;
                let part = MetaPart::WithoutExtendedData;
                if let Ok((data, _)) = try_read_content_meta(self.platform, &path, part) {
                    let size = storage.size_from_content_id(*id)?;
                    self.add_package_content_meta(&data, &meta_info(*id, size))?;
                }
            }
            offset += count as i32;
        }
        self.database.commit()
    }

    /// Adds everything in a package, which is a directory with contents.
    pub fn build_from_package(&self, package: &ContentRoot) -> Result {
        for_each_content_meta(self.platform, package, |entry, data| {
            let id = entry
                .name()
                .get(..32)
                .and_then(ContentId::parse)
                .ok_or(ncm::INVALID_PACKAGE_FORMAT)?;
            self.add_package_content_meta(&data, &meta_info(id, entry.file_size))
        })?;
        self.database.commit()
    }

    /// Removes everything from the database.
    pub fn cleanup(&self) -> Result {
        let mut keys = [ContentMetaKey::default(); 0x40];
        loop {
            let count = self.database.list_all(&mut keys)?.written;
            for key in &keys[..count] {
                self.database.remove(*key)?;
            }
            if count < keys.len() {
                return self.database.commit();
            }
        }
    }
}

impl core::fmt::Debug for ContentMetaDatabaseBuilder<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ContentMetaDatabaseBuilder")
            .finish_non_exhaustive()
    }
}

fn meta_info(id: ContentId, size: i64) -> ContentInfo {
    let attributes: ContentAttributes = ContentInfo::DEFAULT_ATTRIBUTES;
    ContentInfo::new(id, size as u64, attributes, ContentType::META, 0)
}

/// Lists the applications in a package.
pub fn list_application_package(
    platform: &dyn Platform,
    package: &ContentRoot,
    ids: &mut [ApplicationId],
) -> Result<usize> {
    let mut count = 0;
    for_each_content_meta(platform, package, |_, data| {
        let key = PackagedContentMetaReader::new(&data)?.key();
        if key.content_type == ContentMetaType::APPLICATION {
            *ids.get_mut(count).ok_or(ncm::BUFFER_INSUFFICIENT)? = ApplicationId(key.id);
            count += 1;
        }
        Ok(())
    })?;
    Ok(count)
}

#[doc(alias = "ForEachFileInDirectory")]
fn for_each_content_meta(
    platform: &dyn Platform,
    package: &ContentRoot,
    mut f: impl FnMut(&DirectoryEntry, Vec<u8>) -> Result,
) -> Result {
    let directory = package.file_system()?.open_directory(
        package.resolve(Path::ROOT)?.as_path(),
        OpenDirectoryMode::FILE,
    )?;
    let mut entry = DirectoryEntry::zeroed();
    while directory.read(core::slice::from_mut(&mut entry))? != 0 {
        if !entry.name().ends_with(META_EXTENSION) {
            continue;
        }
        let mut path = Path::ROOT.to_buf()?;
        path.append_child(entry.name())?;
        let path = package.common_path(path.as_path())?;
        let (data, _) = try_read_content_meta(platform, &path, MetaPart::WithoutExtendedData)?;
        f(&entry, data)?;
    }
    Ok(())
}
