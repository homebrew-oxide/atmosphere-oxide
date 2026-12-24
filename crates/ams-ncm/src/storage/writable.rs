// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

use ams_fs::{
    ContentAttributes, DirectoryEntry, DirectoryEntryType, File, OpenMode, PathBuf, QueryId,
    WriteOption,
};
use ams_ncm_types::{ContentId, PlaceHolderId, ProgramId};
use ams_os::Mutex;
use ams_results::{Error, Result, fs, ncm};

use super::directory::{FileIterator, Visit, traverse};
use super::place_holder::{self, PlaceHolderFiles};
use super::refuse;
use crate::storage::{ContentLayout, PlaceHolderLayout};
use crate::{ContentRoot, ContentStorage, Path, Platform, RightsId, RightsIdCache, files};

const DIRECTORY: ams_fs::Path<'static> = ams_fs::Path::from_static("/registered");

const ID_LENGTH: usize = 32;

/// Returns the ID at the start of the name of a file.
fn content_id_of(entry: &DirectoryEntry) -> Option<ContentId> {
    entry.name().get(..ID_LENGTH).and_then(ContentId::parse)
}

#[doc(alias = "GetPlaceHolderIdFromFileName")]
fn place_holder_id_of(entry: &DirectoryEntry) -> Result<PlaceHolderId> {
    entry
        .name()
        .strip_suffix(b".nca")
        .and_then(PlaceHolderId::parse)
        .ok_or(ncm::INVALID_PLACE_HOLDER_FILE)
}

fn content_not_found(error: Error) -> Error {
    match error {
        fs::PATH_NOT_FOUND => ncm::CONTENT_NOT_FOUND,
        error => error,
    }
}

/// The errors of a file that moves between contents and placeholders.
fn rename_error(error: Error) -> Error {
    match error {
        fs::PATH_NOT_FOUND => ncm::PLACE_HOLDER_NOT_FOUND,
        fs::PATH_ALREADY_EXISTS => ncm::CONTENT_ALREADY_EXISTS,
        error => error,
    }
}

/// What stays open between two requests.
#[derive(Default)]
struct OpenFiles {
    content: Option<(ContentId, Box<dyn File>)>,
    /// The number of the next content, and the place where it is.
    list: Option<(i32, FileIterator)>,
}

/// Contents and placeholders in the directories of a file system.
#[doc(alias = "ContentStorageImpl")]
pub struct WritableContentStorage {
    root: ContentRoot,
    platform: Arc<dyn Platform>,
    layout: ContentLayout,
    place_holders: PlaceHolderFiles,
    rights_ids: Arc<RightsIdCache>,
    is_disabled: AtomicBool,
    open_files: Mutex<OpenFiles>,
}

impl WritableContentStorage {
    /// Creates the directories that every storage has.
    #[doc(alias = "InitializeBase")]
    pub fn create(root: &ContentRoot) -> Result {
        root.ensure_directory(DIRECTORY)?;
        root.ensure_directory(place_holder::DIRECTORY)
    }

    /// Deletes all contents and placeholders.
    #[doc(alias = "CleanupBase")]
    pub fn cleanup(root: &ContentRoot) -> Result {
        root.clean_directory(DIRECTORY)?;
        root.clean_directory(place_holder::DIRECTORY)
    }

    /// Checks that the directories that every storage has exist.
    #[doc(alias = "VerifyBase")]
    pub fn verify(root: &ContentRoot) -> Result {
        if !root.has_directory(ams_fs::Path::ROOT)? {
            return Err(ncm::CONTENT_STORAGE_BASE_NOT_FOUND);
        }
        let has_contents = root.has_directory(DIRECTORY)?;
        let has_place_holders = root.has_directory(place_holder::DIRECTORY)?;
        match (has_contents, has_place_holders) {
            (true, true) => Ok(()),
            (false, false) => Err(ncm::CONTENT_STORAGE_BASE_NOT_FOUND),
            _ => Err(ncm::INVALID_CONTENT_STORAGE_BASE),
        }
    }

    /// Opens a storage that exists.
    ///
    /// With `delay_flush` all writes to placeholders reach the storage immediately. Otherwise they
    /// do so when the file is closed.
    #[doc(alias = "Initialize")]
    pub fn open(
        root: ContentRoot,
        platform: Arc<dyn Platform>,
        layout: ContentLayout,
        place_holder_layout: PlaceHolderLayout,
        delay_flush: bool,
        rights_ids: Arc<RightsIdCache>,
    ) -> Result<Self> {
        Self::verify(&root)?;
        Ok(Self {
            place_holders: PlaceHolderFiles::new(root.clone(), place_holder_layout, delay_flush),
            root,
            platform,
            layout,
            rights_ids,
            is_disabled: AtomicBool::new(false),
            open_files: Mutex::new(OpenFiles::default()),
        })
    }

    #[doc(alias = "EnsureEnabled")]
    fn check_enabled(&self) -> Result {
        if self.is_disabled.load(Ordering::Relaxed) {
            return Err(ncm::INVALID_CONTENT_STORAGE);
        }
        Ok(())
    }

    #[doc(alias = "InvalidateFileCache")]
    fn close_files(&self) {
        *self.open_files.lock() = OpenFiles::default();
    }

    #[doc(alias = "MakeContentPath")]
    fn file_path(&self, content_id: ContentId) -> Result<PathBuf> {
        self.layout.path("/registered", content_id)
    }

    #[doc(alias = "EnsureContentDirectory")]
    fn ensure_directory_of(&self, content_id: ContentId) -> Result {
        self.root
            .ensure_parent_directory(self.file_path(content_id)?.as_path())
    }

    /// Marks all directories that have the name of a file.
    fn repair_directory(&self, path: ams_fs::Path<'_>) -> Result {
        traverse(&self.root, path, self.layout.depth(), &mut |path, entry| {
            if entry.entry_type() != DirectoryEntryType::DIRECTORY
                || place_holder_id_of(entry).is_err()
            {
                return Ok(Visit::Continue);
            }
            let result = self.root.file_system()?.query_entry(
                &mut [],
                &[],
                QueryId::SET_CONCATENATION_FILE_ATTRIBUTE,
                self.root.resolve(path)?.as_path(),
            );
            Ok(match result {
                Ok(()) => Visit::ReadAgain,
                Err(_) => Visit::Continue,
            })
        })
    }
}

impl ContentStorage for WritableContentStorage {
    fn generate_place_holder_id(&self) -> Result<PlaceHolderId> {
        self.check_enabled()?;
        Ok(ams_os::random_uuid().into())
    }

    fn create_place_holder(
        &self,
        place_holder_id: PlaceHolderId,
        content_id: ContentId,
        size: i64,
    ) -> Result {
        self.check_enabled()?;
        self.ensure_directory_of(content_id)?;
        self.place_holders.create(place_holder_id, size)
    }

    fn delete_place_holder(&self, place_holder_id: PlaceHolderId) -> Result {
        self.check_enabled()?;
        self.place_holders.delete(place_holder_id)
    }

    fn has_place_holder(&self, place_holder_id: PlaceHolderId) -> Result<bool> {
        self.check_enabled()?;
        self.place_holders.has(place_holder_id)
    }

    fn write_place_holder(
        &self,
        place_holder_id: PlaceHolderId,
        offset: i64,
        data: &[u8],
    ) -> Result {
        if offset < 0 {
            return Err(ncm::INVALID_OFFSET);
        }
        self.check_enabled()?;
        self.place_holders.write(place_holder_id, offset, data)
    }

    fn register(&self, place_holder_id: PlaceHolderId, content_id: ContentId) -> Result {
        self.close_files();
        self.check_enabled()?;
        let place_holder = self.place_holders.closed_path(place_holder_id)?;
        let content = self.file_path(content_id)?;
        self.root
            .rename_file(place_holder.as_path(), content.as_path())
            .map_err(rename_error)
    }

    fn delete(&self, content_id: ContentId) -> Result {
        self.check_enabled()?;
        self.close_files();
        let path = self.root.resolve(self.file_path(content_id)?.as_path())?;
        self.root
            .file_system()?
            .delete_file(path.as_path())
            .map_err(content_not_found)
    }

    fn has(&self, content_id: ContentId) -> Result<bool> {
        self.check_enabled()?;
        self.root.has_file(self.file_path(content_id)?.as_path())
    }

    fn path(&self, content_id: ContentId) -> Result<Path> {
        self.check_enabled()?;
        self.root.common_path(self.file_path(content_id)?.as_path())
    }

    fn place_holder_path(&self, place_holder_id: PlaceHolderId) -> Result<Path> {
        self.check_enabled()?;
        let path = self.place_holders.closed_path(place_holder_id)?;
        self.root.common_path(path.as_path())
    }

    fn cleanup_all_place_holder(&self) -> Result {
        self.check_enabled()?;
        self.place_holders.close_all();
        // Placeholders that stay only take space.
        let _ = self.root.clean_directory(place_holder::DIRECTORY);
        Ok(())
    }

    fn list_place_holder(&self, ids: &mut [PlaceHolderId]) -> Result<usize> {
        self.check_enabled()?;
        let mut count = 0;
        let depth = self.place_holders.layout().depth();
        traverse(
            &self.root,
            place_holder::DIRECTORY,
            depth,
            &mut |_, entry| {
                if entry.entry_type() == DirectoryEntryType::FILE {
                    let id = ids.get_mut(count).ok_or(ncm::BUFFER_INSUFFICIENT)?;
                    *id = place_holder_id_of(entry)?;
                    count += 1;
                }
                Ok(Visit::Continue)
            },
        )?;
        Ok(count)
    }

    fn content_count(&self) -> Result<i32> {
        self.check_enabled()?;
        let mut count = 0;
        traverse(
            &self.root,
            DIRECTORY,
            self.layout.depth(),
            &mut |_, entry| {
                count += i32::from(entry.entry_type() == DirectoryEntryType::FILE);
                Ok(Visit::Continue)
            },
        )?;
        Ok(count)
    }

    fn list_content_id(&self, ids: &mut [ContentId], offset: i32) -> Result<usize> {
        if offset < 0 {
            return Err(ncm::INVALID_OFFSET);
        }
        self.check_enabled()?;

        let list = &mut self.open_files.lock().list;
        let mut files = match list.take() {
            Some((next, files)) if next == offset => files,
            _ => {
                let mut files =
                    FileIterator::new(self.root.clone(), DIRECTORY, self.layout.depth())?;
                let mut skipped = 0;
                while skipped < offset {
                    let Some(entry) = files.next()? else {
                        return Ok(0);
                    };
                    skipped += i32::from(content_id_of(&entry).is_some());
                }
                files
            }
        };

        let mut count = 0;
        while count < ids.len() {
            let Some(entry) = files.next()? else {
                break;
            };
            if let Some(id) = content_id_of(&entry) {
                ids[count] = id;
                count += 1;
            }
        }
        *list = Some((offset.saturating_add(count as i32), files));
        Ok(count)
    }

    fn size_from_content_id(&self, content_id: ContentId) -> Result<i64> {
        self.check_enabled()?;
        self.root
            .open_file(self.file_path(content_id)?.as_path(), OpenMode::READ)?
            .size()
    }

    fn disable_forcibly(&self) -> Result {
        self.is_disabled.store(true, Ordering::Relaxed);
        self.close_files();
        self.place_holders.close_all();
        Ok(())
    }

    fn revert_to_place_holder(
        &self,
        place_holder_id: PlaceHolderId,
        old_content_id: ContentId,
        new_content_id: ContentId,
    ) -> Result {
        self.check_enabled()?;
        self.close_files();
        self.ensure_directory_of(new_content_id)?;
        self.place_holders.ensure_directory(place_holder_id)?;
        let place_holder = self.place_holders.closed_path(place_holder_id)?;
        let content = self.file_path(old_content_id)?;
        self.root
            .rename_file(content.as_path(), place_holder.as_path())
            .map_err(rename_error)
    }

    fn set_place_holder_size(&self, place_holder_id: PlaceHolderId, size: i64) -> Result {
        self.check_enabled()?;
        self.place_holders.set_size(place_holder_id, size)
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

        let mut open_files = self.open_files.lock();
        let file = match open_files.content.take_if(|(id, _)| *id == content_id) {
            Some((_, file)) => file,
            None => {
                *open_files = OpenFiles::default();
                self.root
                    .open_file(self.file_path(content_id)?.as_path(), OpenMode::READ)
                    .map_err(content_not_found)?
            }
        };
        let (_, file) = open_files.content.insert((content_id, file));
        files::read_exact(&**file, offset, buffer)
    }

    fn rights_id_from_place_holder_id(
        &self,
        place_holder_id: PlaceHolderId,
        attributes: ContentAttributes,
    ) -> Result<RightsId> {
        let path = self.place_holder_path(place_holder_id)?;
        self.platform.rights_id(&path, attributes)
    }

    fn rights_id_from_content_id(
        &self,
        content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<RightsId> {
        self.check_enabled()?;
        if let Some(rights_id) = self.rights_ids.find(content_id) {
            return Ok(rights_id);
        }
        let path = self.path(content_id)?;
        let rights_id = self.platform.rights_id(&path, attributes)?;
        self.rights_ids.store(content_id, rights_id);
        Ok(rights_id)
    }

    /// # Panics
    ///
    /// Panics on consoles that are not for developers.
    fn write_content_for_debug(&self, content_id: ContentId, offset: i64, data: &[u8]) -> Result {
        if offset < 0 {
            return Err(ncm::INVALID_OFFSET);
        }
        self.check_enabled()?;
        assert!(self.platform.is_development());

        self.close_files();
        self.root
            .open_file(self.file_path(content_id)?.as_path(), OpenMode::WRITE)?
            .write(offset, data, WriteOption::FLUSH)
    }

    fn free_space_size(&self) -> Result<i64> {
        let path = self.root.resolve(ams_fs::Path::ROOT)?;
        self.root.file_system()?.free_space_size(path.as_path())
    }

    fn total_space_size(&self) -> Result<i64> {
        let path = self.root.resolve(ams_fs::Path::ROOT)?;
        self.root.file_system()?.total_space_size(path.as_path())
    }

    fn flush_place_holder(&self) -> Result {
        self.place_holders.close_all();
        Ok(())
    }

    fn size_from_place_holder_id(&self, place_holder_id: PlaceHolderId) -> Result<i64> {
        self.check_enabled()?;
        self.place_holders.size(place_holder_id)
    }

    fn repair_invalid_file_attribute(&self) -> Result {
        self.repair_directory(DIRECTORY)?;
        self.place_holders.close_all();
        self.repair_directory(place_holder::DIRECTORY)
    }

    fn rights_id_from_place_holder_id_with_cache(
        &self,
        place_holder_id: PlaceHolderId,
        cache_content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<RightsId> {
        self.check_enabled()?;
        if let Some(rights_id) = self.rights_ids.find(cache_content_id) {
            return Ok(rights_id);
        }
        let path = self.place_holder_path(place_holder_id)?;
        let rights_id = self.platform.rights_id(&path, attributes)?;
        self.rights_ids.store(cache_content_id, rights_id);
        Ok(rights_id)
    }

    refuse!(ncm::INVALID_OPERATION; register_path, clear_registered_path);

    fn program_id(
        &self,
        content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<ProgramId> {
        let path = self.path(content_id)?;
        self.platform.program_id(&path, attributes)
    }
}

impl fmt::Debug for WritableContentStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WritableContentStorage")
            .field("root", &self.root)
            .field("layout", &self.layout)
            .finish_non_exhaustive()
    }
}
