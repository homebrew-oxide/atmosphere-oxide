// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

use ams_fs::ContentAttributes;
use ams_ncm_types::{ContentId, PlaceHolderId, ProgramId};
use ams_os::Mutex;
use ams_results::{Result, fs, ncm};

use super::refuse;
use crate::{ContentStorage, Path, Platform, RightsId};

/// The paths of contents that are on a computer.
#[derive(Default)]
pub struct RegisteredHostContent {
    paths: Mutex<Vec<(ContentId, Path)>>,
}

impl RegisteredHostContent {
    pub const fn new() -> Self {
        Self {
            paths: Mutex::new(Vec::new()),
        }
    }

    pub fn register_path(&self, content_id: ContentId, path: &Path) -> Result {
        let mut paths = self.paths.lock();
        if let Some((_, known)) = paths.iter_mut().find(|(id, _)| *id == content_id) {
            *known = *path;
            return Ok(());
        }
        paths.try_reserve(1).map_err(|_| ncm::BUFFER_INSUFFICIENT)?;
        paths.push((content_id, *path));
        Ok(())
    }

    pub fn path(&self, content_id: ContentId) -> Result<Path> {
        self.paths
            .lock()
            .iter()
            .find(|(id, _)| *id == content_id)
            .map(|(_, path)| *path)
            .ok_or(ncm::CONTENT_NOT_FOUND)
    }

    pub fn clear_paths(&self) {
        *self.paths.lock() = Vec::new();
    }
}

impl fmt::Debug for RegisteredHostContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisteredHostContent")
            .finish_non_exhaustive()
    }
}

/// Contents that a console for developers runs from a computer.
#[doc(alias = "HostContentStorageImpl")]
pub struct HostContentStorage {
    contents: Arc<RegisteredHostContent>,
    platform: Arc<dyn Platform>,
    is_disabled: AtomicBool,
}

impl HostContentStorage {
    pub const fn new(contents: Arc<RegisteredHostContent>, platform: Arc<dyn Platform>) -> Self {
        Self {
            contents,
            platform,
            is_disabled: AtomicBool::new(false),
        }
    }
}

impl ContentStorage for HostContentStorage {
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
    refuse!(ncm::INVALID_OPERATION; size_from_content_id, read_content_id_file);

    fn has(&self, content_id: ContentId) -> Result<bool> {
        match self.path(content_id) {
            Ok(_) => Ok(true),
            Err(ncm::CONTENT_NOT_FOUND) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn path(&self, content_id: ContentId) -> Result<Path> {
        if self.is_disabled.load(Ordering::Relaxed) {
            return Err(ncm::INVALID_CONTENT_STORAGE);
        }
        self.contents.path(content_id)
    }

    fn disable_forcibly(&self) -> Result {
        self.is_disabled.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn rights_id_from_content_id(
        &self,
        content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<RightsId> {
        let path = self.path(content_id)?;
        match self.platform.rights_id(&path, attributes) {
            // Contents on a computer can be directories, which need no ticket.
            Err(error) if error.code() == fs::TARGET_NOT_FOUND => Ok(RightsId::default()),
            result => result,
        }
    }

    fn free_space_size(&self) -> Result<i64> {
        Ok(0)
    }

    fn total_space_size(&self) -> Result<i64> {
        Ok(0)
    }

    /// # Panics
    ///
    /// Panics on consoles that are not for developers.
    fn register_path(&self, content_id: ContentId, path: &Path) -> Result {
        assert!(self.platform.is_development());
        self.contents.register_path(content_id, path)
    }

    /// # Panics
    ///
    /// Panics on consoles that are not for developers.
    fn clear_registered_path(&self) -> Result {
        assert!(self.platform.is_development());
        self.contents.clear_paths();
        Ok(())
    }

    fn program_id(
        &self,
        content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<ProgramId> {
        let path = self.path(content_id)?;
        let name = path.as_bytes();
        if !name.strip_suffix(b"/").unwrap_or(name).ends_with(b".ncd") {
            return Err(ncm::INVALID_CONTENT_META_DIRECTORY);
        }
        self.platform.program_id(&path, attributes)
    }
}

impl fmt::Debug for HostContentStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostContentStorage").finish_non_exhaustive()
    }
}
