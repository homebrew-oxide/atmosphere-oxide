// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Directories with system updates.

use alloc::format;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::iter;

use ams_crypto::Digest;
use ams_fs::{
    DirectoryEntry, FileSystem, OpenDirectoryMode, OpenMode, PathBuf, PathFlags, try_buffer,
};
use ams_ncm::meta::{
    MetaPart, PackagedContentInfo, PackagedContentMetaReader, SystemUpdateMetaExtendedDataReader,
    try_read_content_meta,
};
use ams_ncm::{ContentMetaAttributes, ContentMetaInfo, ContentRoot, Path, Platform};
use ams_ncm_types::{ContentId, ContentMetaType, ContentType};
use ams_results::{Result, fs, ncm};

use crate::content_meta::SD_CARD;
use crate::{UpdateInformation, UpdateValidationInfo};

#[cfg(target_os = "horizon")]
use ams_crypto_arm64::Sha256;

#[cfg(not(target_os = "horizon"))]
type Sha256 = ams_crypto::Sha256;

const CONTENT_META_SUFFIX: &[u8] = b".cnmt.nca";

/// Packages before 2.0.0 say that they have the driver for exFAT, but they do not, and the console
/// does not start with them.
#[doc(alias = "MinimumVersionForExFatDriver")]
const EXFAT_DRIVER_VERSION_MIN: u32 = 65536;

#[doc(alias = "IsExFatDriverSupported")]
fn has_exfat_driver(info: &ContentMetaInfo) -> bool {
    let attribute = ContentMetaAttributes::INCLUDES_EX_FAT_DRIVER;
    info.version >= EXFAT_DRIVER_VERSION_MIN && info.attributes.contains(attribute)
}

/// Returns memory for pieces of contents, and less of it when there is not enough.
fn work_buffer() -> Result<Vec<u8>> {
    const SIZE_MAX: usize = 1 << 20;
    const SIZE_MIN: usize = 16 << 10;

    iter::successors(Some(SIZE_MAX), |size| Some(size / 2))
        .take_while(|&size| size >= SIZE_MIN)
        .find_map(|size| try_buffer(size, fs::ALLOCATION_MEMORY_FAILED_NEW).ok())
        .ok_or(fs::ALLOCATION_MEMORY_FAILED_NEW)
}

/// What a check of all contents has found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Validation {
    /// About the contents that every console needs.
    pub result: Result,
    /// About the contents with the driver for exFAT.
    pub exfat_result: Result,
    pub info: UpdateValidationInfo,
}

/// A directory on the SD card with the contents of a system update.
pub struct Package<'a> {
    platform: &'a dyn Platform,
    file_system: Arc<dyn FileSystem>,
    directory: PathBuf,
    common_path: Path,
}

impl<'a> Package<'a> {
    /// `path` has to start with a slash.
    #[doc(alias = "FormatUserPackagePath")]
    pub fn new(
        platform: &'a dyn Platform,
        sd_card: Arc<dyn FileSystem>,
        path: &Path,
    ) -> Result<Self> {
        if !path.as_bytes().starts_with(b"/") {
            return Err(fs::INVALID_PATH.into());
        }
        let directory = PathBuf::new(path.as_bytes(), PathFlags::empty())?;
        let mut common_path = Vec::new();
        common_path.extend_from_slice(SD_CARD);
        common_path.push(b':');
        if directory.as_path() != ams_fs::Path::ROOT {
            common_path.extend_from_slice(directory.as_path().as_bytes());
        }
        Ok(Self {
            platform,
            file_system: sd_card,
            directory,
            common_path: Path::new(&common_path)?,
        })
    }

    pub fn root(&self) -> Result<ContentRoot> {
        let directory = self.directory.as_path();
        ContentRoot::new(self.file_system.clone(), directory, self.common_path)
    }

    #[doc(alias = "LoadContentMeta")]
    fn read_content_meta(&self, name: &[u8]) -> Result<Vec<u8>> {
        let path = [self.common_path.as_bytes(), b"/", name].concat();
        let (data, _) = try_read_content_meta(self.platform, &Path::new(&path)?, MetaPart::All)?;
        Ok(data)
    }

    /// Reads all content metas, together with the names of their files.
    #[doc(alias = "ForEachFileInDirectory")]
    fn content_metas(&self) -> Result<impl Iterator<Item = Result<(DirectoryEntry, Vec<u8>)>>> {
        let directory = self.directory.as_path();
        let directory = self
            .file_system
            .open_directory(directory, OpenDirectoryMode::FILE)?;
        let next = move || -> Result<Option<(DirectoryEntry, Vec<u8>)>> {
            let mut entry = DirectoryEntry::default();
            while directory.read(core::slice::from_mut(&mut entry))? != 0 {
                if entry.name().ends_with(CONTENT_META_SUFFIX) {
                    let data = self.read_content_meta(entry.name())?;
                    return Ok(Some((entry, data)));
                }
            }
            Ok(None)
        };
        Ok(iter::repeat_with(next).map_while(Result::transpose))
    }

    /// Returns the content meta of the system update.
    #[doc(alias = "GetSystemUpdateUpdateContentInfoFromPackage")]
    fn system_update(&self) -> Result<Vec<u8>> {
        for content_meta in self.content_metas()? {
            let (entry, data) = content_meta?;
            let reader = PackagedContentMetaReader::new(&data)?;
            if reader.header().content_type != ContentMetaType::SYSTEM_UPDATE {
                continue;
            }
            // The installation finds the file by its ID, whatever comes after it in the name.
            let id = entry.name().get(..32).and_then(ContentId::parse);
            let id = id.ok_or(ncm::INVALID_PACKAGE_FORMAT)?;
            return self.read_content_meta(format!("{id}.cnmt.nca").as_bytes());
        }
        Err(ncm::SYSTEM_UPDATE_NOT_FOUND_IN_PACKAGE)
    }

    #[doc(alias = "GetUpdateInformation")]
    pub fn information(&self) -> Result<UpdateInformation> {
        let data = self.system_update()?;
        let reader = PackagedContentMetaReader::new(&data)?;
        let has_exfat_driver = reader.content_metas().any(|info| {
            info.content_type == ContentMetaType::BOOT_IMAGE_PACKAGE && has_exfat_driver(&info)
        });
        let mut information = UpdateInformation {
            version: reader.header().version,
            exfat_supported: has_exfat_driver.into(),
            ..Default::default()
        };
        if reader.extended_data_size() != 0 {
            let extended_data = SystemUpdateMetaExtendedDataReader::new(reader.extended_data()?)?;
            let count = extended_data.variation_count();
            let ids = information.firmware_variation_ids.get_mut(..count);
            let ids = ids.ok_or(ncm::INVALID_FIRMWARE_VARIATION)?;
            for (index, id) in ids.iter_mut().enumerate() {
                *id = extended_data.variation_id(index)?.0;
            }
            information.firmware_variation_count = count as u32;
        }
        Ok(information)
    }

    /// Checks that all contents of the update are there and have the right hashes.
    #[doc(alias = "ValidateSystemUpdate")]
    pub fn validate(&self) -> Result<Validation> {
        let update = self.system_update()?;
        let update = PackagedContentMetaReader::new(&update)?;
        let mut needed: Vec<(ContentMetaInfo, bool)> =
            update.content_metas().map(|info| (info, false)).collect();
        let mut buffer = work_buffer()?;

        for content_meta in self.content_metas()? {
            let (_, data) = content_meta?;
            let reader = PackagedContentMetaReader::new(&data)?;
            let key = reader.key();
            let Some((_, is_valid)) = needed.iter_mut().find(|(info, _)| info.key() == key) else {
                continue;
            };
            for content in reader.contents() {
                if let Err(error) = self.check_content(&content, &mut buffer) {
                    return Ok(Validation {
                        result: Err(error),
                        exfat_result: Ok(()),
                        info: UpdateValidationInfo {
                            invalid_key: key,
                            invalid_content_id: content.info.content_id,
                        },
                    });
                }
            }
            *is_valid = true;
        }

        let mut validation = Validation {
            result: Ok(()),
            exfat_result: Ok(()),
            info: UpdateValidationInfo::default(),
        };
        for (info, _) in needed.iter().filter(|(_, is_valid)| !is_valid) {
            validation.info.invalid_key = info.key();
            if !has_exfat_driver(info) {
                validation.result = Err(fs::PATH_NOT_FOUND);
                break;
            }
            // Something that every console needs could still be missing.
            validation.exfat_result = Err(fs::PATH_NOT_FOUND);
        }
        Ok(validation)
    }

    fn check_content(&self, content: &PackagedContentInfo, buffer: &mut [u8]) -> Result {
        let id = content.info.content_id;
        let name = match content.info.content_type {
            ContentType::META => PathBuf::fixed(format_args!("/{id}.cnmt.nca")),
            _ => PathBuf::fixed(format_args!("/{id}.nca")),
        }?;
        let path = self.directory.as_path().join(name.as_path())?;
        let file = self.file_system.open_file(path.as_path(), OpenMode::READ)?;
        let size = content.info.size();
        if u64::try_from(file.size()?) != Ok(size) {
            return Err(ncm::INVALID_CONTENT_HASH);
        }

        let mut hash = Sha256::new();
        for offset in (0..size).step_by(buffer.len()) {
            let piece = buffer.len().min((size - offset) as usize);
            file.read_exact(offset as i64, &mut buffer[..piece])?;
            hash.update(&buffer[..piece]);
        }
        match hash.finish() == content.digest.0 {
            true => Ok(()),
            false => Err(ncm::INVALID_CONTENT_HASH),
        }
    }
}
