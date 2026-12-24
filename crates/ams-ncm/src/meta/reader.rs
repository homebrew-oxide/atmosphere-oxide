// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use ams_fs::try_buffer;
use ams_ncm_types::{
    ApplicationId, ContentId, ContentInstallType, ContentMetaKey, ContentMetaType, ContentType,
    StorageId,
};
use ams_results::{Result, ncm};
use bytemuck::{Pod, pod_read_unaligned};

use super::{
    AddOnContentMetaExtendedHeader, ContentMetaHeader, DeltaMetaExtendedHeader, Digest,
    InstallContentInfo, InstallContentMetaHeader, PackagedContentInfo, PackagedContentMetaHeader,
    PatchMetaExtendedDataReader, PatchMetaExtendedHeader, SystemUpdateMetaExtendedHeader,
};
use crate::{ContentInfo, ContentMetaInfo, MAX_CLUSTER_SIZE, calculate_required_size};

/// The header of one kind of content meta.
pub trait MetaHeader: Pod {
    fn extended_header_size(&self) -> usize;

    fn content_count(&self) -> usize;

    fn content_meta_count(&self) -> usize;
}

/// What one kind of content meta has about each content.
pub trait MetaContentInfo: Pod {
    fn content_info(&self) -> &ContentInfo;
}

macro_rules! headers {
    ($($header:ident),+) => {$(
        impl MetaHeader for $header {
            fn extended_header_size(&self) -> usize {
                self.extended_header_size.into()
            }

            fn content_count(&self) -> usize {
                self.content_count.into()
            }

            fn content_meta_count(&self) -> usize {
                self.content_meta_count.into()
            }
        }
    )+};
}

headers!(ContentMetaHeader, PackagedContentMetaHeader);

impl MetaContentInfo for ContentInfo {
    fn content_info(&self) -> &ContentInfo {
        self
    }
}

impl MetaContentInfo for PackagedContentInfo {
    fn content_info(&self) -> &ContentInfo {
        &self.info
    }
}

impl MetaContentInfo for InstallContentInfo {
    fn content_info(&self) -> &ContentInfo {
        &self.info
    }
}

const META_INFO_SIZE: usize = size_of::<ContentMetaInfo>();

/// Reads a content meta. The data can come from anywhere and need no alignment.
#[doc(alias = "ContentMetaAccessor")]
pub struct MetaReader<'a, H, I> {
    data: &'a [u8],
    header: H,
    infos: PhantomData<fn() -> I>,
}

/// Reads a content meta of the database.
pub type ContentMetaReader<'a> = MetaReader<'a, ContentMetaHeader, ContentInfo>;

/// Reads a content meta of a package.
pub type PackagedContentMetaReader<'a> =
    MetaReader<'a, PackagedContentMetaHeader, PackagedContentInfo>;

/// Reads a content meta of an unfinished installation.
pub type InstallContentMetaReader<'a> =
    MetaReader<'a, InstallContentMetaHeader, InstallContentInfo>;

impl<H, I> Clone for MetaReader<'_, H, I>
where
    H: Copy,
{
    fn clone(&self) -> Self {
        *self
    }
}

impl<H: Copy, I> Copy for MetaReader<'_, H, I> {}

impl<H: fmt::Debug, I> fmt::Debug for MetaReader<'_, H, I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MetaReader")
            .field("header", &self.header)
            .field("size", &self.data.len())
            .finish_non_exhaustive()
    }
}

/// Returns the size of the headers and of all infos.
fn infos_end<H: MetaHeader, I>(header: &H) -> usize {
    size_of::<H>()
        + header.extended_header_size()
        + header.content_count() * size_of::<I>()
        + header.content_meta_count() * META_INFO_SIZE
}

impl<'a, H: MetaHeader, I: MetaContentInfo> MetaReader<'a, H, I> {
    /// Checks that the data have everything that the header counts. Extended data and the digest
    /// can be missing.
    pub fn new(data: &'a [u8]) -> Result<Self> {
        let header = data
            .get(..size_of::<H>())
            .map(pod_read_unaligned::<H>)
            .ok_or(ncm::INVALID_CONTENT_META_FILE_SIZE)?;
        if data.len() < infos_end::<H, I>(&header) {
            return Err(ncm::INVALID_CONTENT_META_FILE_SIZE);
        }
        Ok(Self {
            data,
            header,
            infos: PhantomData,
        })
    }

    #[doc(alias = "GetData")]
    pub const fn as_bytes(&self) -> &'a [u8] {
        self.data
    }

    pub const fn header(&self) -> &H {
        &self.header
    }

    /// Returns the extended header. What the data do not have of it is zero.
    pub fn extended_header<T: Pod>(&self) -> T {
        let header = &self.data[size_of::<H>()..][..self.header.extended_header_size()];
        let mut value = T::zeroed();
        let bytes = bytemuck::bytes_of_mut(&mut value);
        let size = bytes.len().min(header.len());
        bytes[..size].copy_from_slice(&header[..size]);
        value
    }

    fn contents_offset(&self) -> usize {
        size_of::<H>() + self.header.extended_header_size()
    }

    fn content_metas_offset(&self) -> usize {
        self.contents_offset() + self.header.content_count() * size_of::<I>()
    }

    #[doc(alias = "GetContentInfo")]
    pub fn contents(&self) -> impl ExactSizeIterator<Item = I> + 'a {
        self.data[self.contents_offset()..self.content_metas_offset()]
            .chunks_exact(size_of::<I>())
            .map(pod_read_unaligned)
    }

    /// Returns the content with the lowest ID offset of a type.
    #[doc(alias = "GetContentInfo")]
    pub fn content_by_type(&self, content_type: ContentType) -> Option<I> {
        self.contents()
            .filter(|info| info.content_info().content_type == content_type)
            .min_by_key(|info| info.content_info().id_offset)
    }

    #[doc(alias = "GetContentInfo")]
    pub fn content_by_type_and_id_offset(
        &self,
        content_type: ContentType,
        id_offset: u8,
    ) -> Option<I> {
        self.contents().find(|info| {
            let info = info.content_info();
            info.content_type == content_type && info.id_offset == id_offset
        })
    }

    pub fn has_content(&self, id: ContentId) -> bool {
        self.contents()
            .any(|info| info.content_info().content_id == id)
    }

    #[doc(alias = "GetContentMetaInfo")]
    pub fn content_metas(&self) -> impl ExactSizeIterator<Item = ContentMetaInfo> + 'a {
        self.data[self.content_metas_offset()..infos_end::<H, I>(&self.header)]
            .as_chunks::<META_INFO_SIZE>()
            .0
            .iter()
            .map(|info| pod_read_unaligned(info))
    }

    /// Returns the application that contents with `key` belong to.
    #[doc(alias = "GetApplicationId")]
    pub fn application_id_of(&self, key: ContentMetaKey) -> Option<ApplicationId> {
        match key.content_type {
            ContentMetaType::APPLICATION => Some(ApplicationId(key.id)),
            ContentMetaType::PATCH => {
                let header: PatchMetaExtendedHeader = self.extended_header();
                Some(header.application_id)
            }
            ContentMetaType::ADD_ON_CONTENT => {
                let header: AddOnContentMetaExtendedHeader = self.extended_header();
                Some(header.application_id)
            }
            ContentMetaType::DELTA => {
                let header: DeltaMetaExtendedHeader = self.extended_header();
                Some(header.application_id)
            }
            _ => None,
        }
    }

    /// Starts a content meta of another kind with this extended header and one more content.
    fn convert<H2: MetaHeader, I2: MetaContentInfo>(
        &self,
        header: H2,
        capacity: usize,
        meta: &I2,
    ) -> Result<MetaBuilder> {
        let mut builder = MetaBuilder::new(capacity)?;
        builder.push(&header);
        builder.push_bytes(&self.data[size_of::<H>()..self.contents_offset()]);
        builder.push(meta);
        Ok(builder)
    }
}

/// Fills a buffer from the front. The rest stays zero.
struct MetaBuilder {
    buffer: Vec<u8>,
    position: usize,
}

impl MetaBuilder {
    fn new(capacity: usize) -> Result<Self> {
        Ok(Self {
            buffer: try_buffer(capacity, ncm::ALLOCATION_FAILED)?,
            position: 0,
        })
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        self.buffer[self.position..][..bytes.len()].copy_from_slice(bytes);
        self.position += bytes.len();
    }

    fn push<T: Pod>(&mut self, value: &T) {
        self.push_bytes(bytemuck::bytes_of(value));
    }

    fn push_all<T: Pod>(&mut self, values: impl Iterator<Item = T>) {
        values.for_each(|value| self.push(&value));
    }
}

fn size_with<H, I>(
    extended_header_size: usize,
    content_count: usize,
    content_meta_count: usize,
) -> usize {
    size_of::<H>()
        + extended_header_size
        + content_count * size_of::<I>()
        + content_meta_count * META_INFO_SIZE
}

fn count(count: usize) -> Result<u16> {
    u16::try_from(count).map_err(|_| ncm::INVALID_CONTENT_META_FILE_SIZE)
}

impl PackagedContentMetaHeader {
    /// Returns where the extended data start in a file with this header.
    #[doc(alias = "GetExtendedDataOffset")]
    pub fn extended_data_offset(&self) -> usize {
        infos_end::<Self, PackagedContentInfo>(self)
    }
}

impl<'a, I: MetaContentInfo> MetaReader<'a, PackagedContentMetaHeader, I> {
    pub const fn key(&self) -> ContentMetaKey {
        self.header.key()
    }

    pub const fn storage_id(&self) -> StorageId {
        self.header.storage_id
    }

    pub fn application_id(&self) -> Option<ApplicationId> {
        self.application_id_of(self.key())
    }

    pub fn extended_data_size(&self) -> usize {
        let size = match self.header.content_type {
            ContentMetaType::PATCH => {
                let header: PatchMetaExtendedHeader = self.extended_header();
                header.extended_data_size
            }
            ContentMetaType::DELTA => {
                let header: DeltaMetaExtendedHeader = self.extended_header();
                header.extended_data_size
            }
            ContentMetaType::SYSTEM_UPDATE => {
                let header: SystemUpdateMetaExtendedHeader = self.extended_header();
                header.extended_data_size
            }
            _ => 0,
        };
        size as usize
    }

    pub fn extended_data(&self) -> Result<&'a [u8]> {
        self.data[infos_end::<PackagedContentMetaHeader, I>(&self.header)..]
            .get(..self.extended_data_size())
            .ok_or(ncm::INVALID_CONTENT_META_FILE_SIZE)
    }

    fn content_metas_as_bytes(&self) -> &'a [u8] {
        let end = infos_end::<PackagedContentMetaHeader, I>(&self.header);
        &self.data[self.content_metas_offset()..end]
    }
}

impl<'a> PackagedContentMetaReader<'a> {
    /// Returns what is behind the extended data.
    pub fn digest(&self) -> Result<Digest> {
        let start = self.header.extended_data_offset() + self.extended_data_size();
        self.data
            .get(start..)
            .and_then(|data| data.get(..size_of::<Digest>()))
            .map(pod_read_unaligned)
            .ok_or(ncm::INVALID_CONTENT_META_FILE_SIZE)
    }

    pub fn count_delta_fragments(&self) -> usize {
        self.contents()
            .filter(|content| content.info.content_type == ContentType::DELTA_FRAGMENT)
            .count()
    }

    /// Returns the contents that a complete installation has.
    fn contents_without_fragments(&self) -> impl Iterator<Item = PackagedContentInfo> + 'a {
        let is_patch = self.header.content_type == ContentMetaType::PATCH;
        self.contents().filter(move |content| {
            !is_patch || content.info.content_type != ContentType::DELTA_FRAGMENT
        })
    }

    /// Returns the header for a complete installation, which also has the content meta.
    fn converted_header(&self) -> Result<PackagedContentMetaHeader> {
        Ok(PackagedContentMetaHeader {
            content_count: count(self.contents_without_fragments().count() + 1)?,
            ..self.header
        })
    }

    /// Makes the content meta of an installation. `meta` describes the content with this meta.
    ///
    /// The end has zeros in the place of extended data.
    pub fn to_install_content_meta(&self, meta: &InstallContentInfo) -> Result<Vec<u8>> {
        let header = self.converted_header()?;
        let size = size_with::<InstallContentMetaHeader, InstallContentInfo>(
            header.extended_header_size.into(),
            header.content_count.into(),
            header.content_meta_count.into(),
        );
        let mut builder = self.convert(header, size + self.extended_data_size(), meta)?;
        builder.push_all(
            self.contents_without_fragments()
                .map(|content| InstallContentInfo::from_package(&content, header.content_type)),
        );
        builder.push_bytes(self.content_metas_as_bytes());
        Ok(builder.buffer)
    }

    /// Makes the content meta of the database. `meta` describes the content with this meta.
    ///
    /// The end has zeros in the place of fragments that are left out.
    pub fn to_content_meta(&self, meta: &ContentInfo) -> Result<Vec<u8>> {
        let size = size_with::<ContentMetaHeader, ContentInfo>(
            self.header.extended_header_size.into(),
            usize::from(self.header.content_count) + 1,
            self.header.content_meta_count.into(),
        );
        let header = ContentMetaHeader::from(self.converted_header()?);
        let mut builder = self.convert(header, size, meta)?;
        builder.push_all(
            self.contents_without_fragments()
                .map(|content| content.info),
        );
        builder.push_bytes(self.content_metas_as_bytes());
        Ok(builder.buffer)
    }

    /// Makes the content meta of an installation that has only the difference to
    /// `source_version`. Zero stands for any version.
    ///
    /// `extended_data` belong to this content meta.
    #[doc(alias = "GetFragmentOnlyInstallContentMeta")]
    pub fn to_fragment_only_install_content_meta<S: super::ExtendedDataSource>(
        &self,
        meta: &InstallContentInfo,
        extended_data: &mut PatchMetaExtendedDataReader<S>,
        source_version: u32,
    ) -> Result<Vec<u8>> {
        let delta = extended_data.find_delta(source_version, self.header.version)?;
        let mut infos = Vec::new();
        for index in 0..extended_data.delta_header(delta)?.content_count.into() {
            let content = extended_data.delta_content_info(delta, index)?;
            if content.info.content_type != ContentType::META {
                infos.try_reserve(1).map_err(|_| ncm::ALLOCATION_FAILED)?;
                let meta_type = self.header.content_type;
                infos.push(InstallContentInfo::from_package(&content, meta_type));
            }
        }

        let header = InstallContentMetaHeader {
            content_count: count(infos.len() + 1)?,
            install_type: ContentInstallType::FRAGMENT_ONLY,
            ..self.header
        };
        // The header still counts the infos of other content metas, so there is room for them.
        let size = size_with::<InstallContentMetaHeader, InstallContentInfo>(
            header.extended_header_size.into(),
            header.content_count.into(),
            header.content_meta_count.into(),
        );
        let mut builder = self.convert(header, size, meta)?;
        builder.push_all(infos.into_iter());
        Ok(builder.buffer)
    }
}

impl InstallContentMetaReader<'_> {
    /// Returns the space that the contents need on a storage.
    pub fn calculate_content_required_size(&self) -> i64 {
        self.contents()
            .map(|content| calculate_required_size(content.size() as i64, MAX_CLUSTER_SIZE))
            .fold(0, i64::saturating_add)
    }

    /// Makes the content meta of the database. The end has zeros in the place of extended data.
    pub fn to_content_meta(&self) -> Result<Vec<u8>> {
        let size = size_with::<ContentMetaHeader, ContentInfo>(
            self.header.extended_header_size.into(),
            self.header.content_count.into(),
            self.header.content_meta_count.into(),
        );
        let mut builder = MetaBuilder::new(size + self.extended_data_size())?;
        builder.push(&ContentMetaHeader::from(self.header));
        builder
            .push_bytes(&self.data[size_of::<InstallContentMetaHeader>()..self.contents_offset()]);
        builder.push_all(self.contents().map(|content| content.info));
        builder.push_bytes(self.content_metas_as_bytes());
        Ok(builder.buffer)
    }
}

/// Changes a content meta of an unfinished installation.
#[derive(Debug)]
pub struct InstallContentMetaWriter<'a> {
    data: &'a mut [u8],
    header: InstallContentMetaHeader,
}

impl<'a> InstallContentMetaWriter<'a> {
    pub fn new(data: &'a mut [u8]) -> Result<Self> {
        let header = InstallContentMetaReader::new(data)?.header;
        Ok(Self { data, header })
    }

    pub fn reader(&self) -> InstallContentMetaReader<'_> {
        MetaReader {
            data: self.data,
            header: self.header,
            infos: PhantomData,
        }
    }

    fn write_header(&mut self) {
        self.data[..size_of::<InstallContentMetaHeader>()]
            .copy_from_slice(bytemuck::bytes_of(&self.header));
    }

    pub fn set_storage_id(&mut self, storage_id: StorageId) {
        self.header.storage_id = storage_id;
        self.write_header();
    }

    /// Notes that the content meta is in the database.
    pub fn set_committed(&mut self) {
        self.header.committed = 1;
        self.write_header();
    }

    /// Changes one content after the other until there is an error. All changes stay, even those of
    /// the content with the error.
    #[doc(alias = "GetWritableContentInfo")]
    pub fn update_contents(
        &mut self,
        mut f: impl FnMut(&mut InstallContentInfo) -> Result,
    ) -> Result {
        let start = self.reader().contents_offset();
        let size = self.header.content_count() * size_of::<InstallContentInfo>();
        let contents =
            self.data[start..][..size].as_chunks_mut::<{ size_of::<InstallContentInfo>() }>();
        for bytes in contents.0 {
            let mut content = bytemuck::pod_read_unaligned(bytes);
            let result = f(&mut content);
            bytes.copy_from_slice(bytemuck::bytes_of(&content));
            result?;
        }
        Ok(())
    }
}
