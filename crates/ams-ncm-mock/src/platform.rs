// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, Weak};

use ams_fs::{
    BisPartitionId, ContentAttributes, ContentStorageId, FileSystem, SaveDataFlags, SaveDataId,
};
use ams_ncm::{
    ContentRoot, MemoryResourceState, Path, Platform, RightsId, StoragePlatform, SystemSaveDataInfo,
};
use ams_ncm_types::ProgramId;
use ams_results::{Error, Result, fs};

use crate::files::MemoryFileSystem;

/// Files that start with this are contents with a content meta.
pub const META_MAGIC: &[u8] = b"META";

/// The other services as far as contents need them.
#[derive(Default)]
pub struct TestPlatform {
    /// The files in content metas by path.
    pub metas: Mutex<BTreeMap<String, Arc<dyn FileSystem>>>,
    /// The error of contents that are not in `metas`.
    pub meta_error: Option<Error>,
    /// Contents only open with all attributes.
    pub all_attributes_only: bool,
    /// The paths of all requests for tickets.
    pub rights_id_requests: Mutex<Vec<String>>,
    pub console: Mutex<Console>,
}

impl fmt::Debug for TestPlatform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TestPlatform").finish_non_exhaustive()
    }
}

impl TestPlatform {
    /// Adds a package with a content meta.
    pub fn add_meta(&self, path: &str, meta: &[u8]) {
        let files = MemoryFileSystem::new();
        files.write("/readme.txt", b"no content meta");
        files.write("/Application_0100000000001000.cnmt", meta);
        let mut metas = self.metas.lock().unwrap();
        metas.insert(path.to_string(), Arc::new(files));
    }
}

pub struct SaveData {
    pub files: MemoryFileSystem,
    pub flags: SaveDataFlags,
    open: Weak<dyn FileSystem>,
}

impl fmt::Debug for SaveData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SaveData")
            .field("files", &self.files)
            .field("flags", &self.flags)
            .finish_non_exhaustive()
    }
}

/// What is on the storages of a console.
#[derive(Debug, Default)]
pub struct Console {
    pub contents: BTreeMap<u32, MemoryFileSystem>,
    pub partitions: BTreeMap<u32, MemoryFileSystem>,
    pub game_card: Option<MemoryFileSystem>,
    pub sd_card: MemoryFileSystem,
    pub save_data: BTreeMap<SaveDataId, SaveData>,
    pub is_signed: bool,
    /// How often save data was opened. All save data disappears before the opening with the second
    /// number.
    pub save_data_openings: (usize, usize),
}

impl Console {
    pub fn contents(&mut self, id: ContentStorageId) -> MemoryFileSystem {
        let files = self.contents.entry(id.0);
        files.or_default().clone()
    }

    /// Reads a file that has a path of the file system service.
    fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        let (mount_name, path) = path.split_once(":/")?;
        let files = match mount_name {
            "@SystemContent" => self.contents(ContentStorageId::SYSTEM),
            "@SdCardContent" => self.contents(ContentStorageId::SD_CARD),
            "@Sdcard" => self.sd_card.clone(),
            _ => return None,
        };
        files.read(&format!("/{}", path.trim_start_matches('/')))
    }

    pub fn partition(&mut self, id: BisPartitionId) -> MemoryFileSystem {
        let files = self.partitions.entry(id.0);
        files.or_default().clone()
    }
}

pub fn text(path: &Path) -> String {
    String::from_utf8(path.as_bytes().to_vec()).unwrap()
}

/// The ticket of the content at a path is the same for all paths with this length.
pub fn rights_id_of(path: &str) -> RightsId {
    RightsId::new(ams_fs::RightsId([path.len() as u8; 16]), 7)
}

impl Platform for TestPlatform {
    fn rights_id(&self, path: &Path, _attributes: ContentAttributes) -> Result<RightsId> {
        let path = text(path);
        let rights_id = rights_id_of(&path);
        if path.contains("directory") {
            return Err(fs::TARGET_NOT_FOUND);
        }
        self.rights_id_requests.lock().unwrap().push(path);
        Ok(rights_id)
    }

    fn program_id(&self, path: &Path, _attributes: ContentAttributes) -> Result<ProgramId> {
        Ok(ProgramId(path.as_bytes().len() as u64))
    }

    fn open_content_meta(
        &self,
        path: &Path,
        attributes: ContentAttributes,
    ) -> Result<Arc<dyn FileSystem>> {
        if self.all_attributes_only && attributes != ContentAttributes::ALL {
            return Err(fs::NCA_HEADER_SIGNATURE1_VERIFICATION_FAILED);
        }
        let path = text(path);
        if let Some(file_system) = self.metas.lock().unwrap().get(&path) {
            return Ok(file_system.clone());
        }
        let data = self.console.lock().unwrap().read(&path);
        let data = data
            .as_deref()
            .and_then(|data| data.strip_prefix(META_MAGIC));
        let data = data.ok_or(self.meta_error.unwrap_or(fs::TARGET_NOT_FOUND))?;
        let files = MemoryFileSystem::new();
        files.write("/content.cnmt", data);
        Ok(Arc::new(files))
    }

    fn is_development(&self) -> bool {
        true
    }
}

impl StoragePlatform for TestPlatform {
    fn open_content_storage(&self, id: ContentStorageId) -> Result<ContentRoot> {
        let files = self.console.lock().unwrap().contents(id);
        let common_path = match id {
            ContentStorageId::SYSTEM => "@SystemContent:/",
            ContentStorageId::USER => "@UserContent:/",
            ContentStorageId::SD_CARD => "@SdCardContent:/",
            _ => "@SystemContent0:/",
        };
        ContentRoot::new(
            Arc::new(files),
            ams_fs::Path::ROOT,
            Path::new(common_path.as_bytes())?,
        )
    }

    fn open_game_card(&self) -> Result<ContentRoot> {
        let files = self.console.lock().unwrap().game_card.clone();
        ContentRoot::new(
            Arc::new(files.ok_or(fs::GAME_CARD_PRECONDITION_VIOLATION)?),
            ams_fs::Path::ROOT,
            Path::from_static("@GcS00000001:/"),
        )
    }

    fn open_partition(&self, id: BisPartitionId) -> Result<Arc<dyn FileSystem>> {
        Ok(Arc::new(self.console.lock().unwrap().partition(id)))
    }

    fn is_signed_partition(&self, _partition: &dyn FileSystem) -> bool {
        self.console.lock().unwrap().is_signed
    }

    fn open_save_data(&self, info: &SystemSaveDataInfo) -> Result<Arc<dyn FileSystem>> {
        let mut console = self.console.lock().unwrap();
        console.save_data_openings.0 += 1;
        if console.save_data_openings.0 == console.save_data_openings.1 {
            console.save_data.clear();
        }
        let save_data = console.save_data.get_mut(&info.id);
        let save_data = save_data.ok_or(fs::TARGET_NOT_FOUND)?;
        if save_data.open.strong_count() != 0 {
            return Err(fs::TARGET_LOCKED);
        }
        save_data.files.restart();
        let files: Arc<dyn FileSystem> = Arc::new(save_data.files.clone());
        save_data.open = Arc::downgrade(&files);
        Ok(files)
    }

    fn disable_auto_save_data_creation(&self) {}

    fn create_save_data(&self, info: &SystemSaveDataInfo, flags: SaveDataFlags) -> Result {
        let save_data = SaveData {
            files: MemoryFileSystem::new(),
            flags,
            open: Weak::<MemoryFileSystem>::new(),
        };
        let mut console = self.console.lock().unwrap();
        console.save_data.insert(info.id, save_data);
        Ok(())
    }

    fn delete_save_data(&self, info: &SystemSaveDataInfo) -> Result {
        let mut console = self.console.lock().unwrap();
        let deleted = console.save_data.remove(&info.id);
        deleted.map(|_| ()).ok_or(fs::TARGET_NOT_FOUND)
    }

    fn ensure_save_data_flags(&self, info: &SystemSaveDataInfo) -> Result {
        let mut console = self.console.lock().unwrap();
        let save_data = console.save_data.get_mut(&info.id);
        save_data.ok_or(fs::TARGET_NOT_FOUND)?.flags = info.flags;
        Ok(())
    }
}

pub fn heap_state() -> MemoryResourceState {
    MemoryResourceState {
        total_free_size: 0x1234,
        ..Default::default()
    }
}
