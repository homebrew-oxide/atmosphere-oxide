// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

use ams_fs::{ContentAttributes, File, OpenMode, PathBuf};
use ams_ncm_types::{ContentId, PlaceHolderId, ProgramId};
use ams_results::{Result, fs, ncm};

use super::refuse;
use crate::storage::ContentLayout;
use crate::{ContentRoot, ContentStorage, Path, Platform, RightsId};

/// Contents that never change, such as those of a game card. All files are in the root.
#[doc(alias = "ReadOnlyContentStorageImpl")]
pub struct ReadOnlyContentStorage {
    root: ContentRoot,
    platform: Arc<dyn Platform>,
    layout: ContentLayout,
    is_disabled: AtomicBool,
}

impl ReadOnlyContentStorage {
    #[doc(alias = "Initialize")]
    pub const fn new(
        root: ContentRoot,
        platform: Arc<dyn Platform>,
        layout: ContentLayout,
    ) -> Self {
        Self {
            root,
            platform,
            layout,
            is_disabled: AtomicBool::new(false),
        }
    }

    #[doc(alias = "EnsureEnabled")]
    fn check_enabled(&self) -> Result {
        if self.is_disabled.load(Ordering::Relaxed) {
            return Err(ncm::INVALID_CONTENT_STORAGE);
        }
        Ok(())
    }

    fn file_path(&self, content_id: ContentId) -> Result<PathBuf> {
        self.layout.path("", content_id)
    }

    /// Returns the path that a content has if it is a content meta.
    #[doc(alias = "MakeGameCardContentMetaPath")]
    fn meta_path(&self, content_id: ContentId) -> Result<PathBuf> {
        let mut path = self.file_path(content_id)?;
        path.remove_child()?;
        path.append_child(alloc::format!("{content_id}.cnmt.nca").as_bytes())?;
        Ok(path)
    }

    #[doc(alias = "OpenContentIdFileImpl")]
    fn open_file(&self, content_id: ContentId) -> Result<Box<dyn File>> {
        let path = self.file_path(content_id)?;
        match self.root.open_file(path.as_path(), OpenMode::READ) {
            Err(error) if error.code() == fs::PATH_NOT_FOUND => self
                .root
                .open_file(self.meta_path(content_id)?.as_path(), OpenMode::READ),
            result => result,
        }
    }
}

impl ContentStorage for ReadOnlyContentStorage {
    refuse!(
        ncm::NOT_SUPPORTED;
        generate_place_holder_id,
        create_place_holder,
        delete_place_holder,
        has_place_holder,
        write_place_holder,
        register,
        delete,
        place_holder_path,
        cleanup_all_place_holder,
        list_place_holder,
        content_count,
        list_content_id,
        revert_to_place_holder,
        set_place_holder_size,
        rights_id_from_place_holder_id,
        write_content_for_debug,
        flush_place_holder,
        size_from_place_holder_id,
        repair_invalid_file_attribute,
        rights_id_from_place_holder_id_with_cache,
    );
    refuse!(ncm::INVALID_OPERATION; register_path, clear_registered_path);

    fn has(&self, content_id: ContentId) -> Result<bool> {
        self.check_enabled()?;
        Ok(self.root.has_file(self.file_path(content_id)?.as_path())?
            || self.root.has_file(self.meta_path(content_id)?.as_path())?)
    }

    fn path(&self, content_id: ContentId) -> Result<Path> {
        self.check_enabled()?;
        let mut path = self.meta_path(content_id)?;
        if !self.root.has_file(path.as_path())? {
            path = self.file_path(content_id)?;
        }
        self.root.common_path(path.as_path())
    }

    fn size_from_content_id(&self, content_id: ContentId) -> Result<i64> {
        self.check_enabled()?;
        self.open_file(content_id)?.size()
    }

    fn disable_forcibly(&self) -> Result {
        self.is_disabled.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn read_content_id_file(
        &self,
        buffer: &mut [u8],
        content_id: ContentId,
        offset: i64,
    ) -> Result {
        if offset < 0 {
            return Err(ncm::INVALID_OFFSET);
        }
        self.check_enabled()?;
        self.open_file(content_id)?.read_exact(offset, buffer)
    }

    fn rights_id_from_content_id(
        &self,
        content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<RightsId> {
        let path = self.path(content_id)?;
        self.platform.rights_id(&path, attributes)
    }

    fn free_space_size(&self) -> Result<i64> {
        Ok(0)
    }

    fn total_space_size(&self) -> Result<i64> {
        Ok(0)
    }

    fn program_id(
        &self,
        content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<ProgramId> {
        let path = self.path(content_id)?;
        self.platform.program_id(&path, attributes)
    }
}

impl fmt::Debug for ReadOnlyContentStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadOnlyContentStorage")
            .field("root", &self.root)
            .field("layout", &self.layout)
            .finish_non_exhaustive()
    }
}
