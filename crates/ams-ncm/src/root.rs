// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use core::fmt;

use ams_fs::{File, FileSystem, OpenMode, PathBuf};
use ams_os::Mutex;
use ams_results::{Result, fs};

use crate::{Path, files};

/// A directory with contents, and the name that it has for the file system service.
///
/// The functions take paths that start at the directory. Clones share the file system.
#[derive(Clone)]
pub struct ContentRoot {
    file_system: Arc<Mutex<Option<Arc<dyn FileSystem>>>>,
    directory: Arc<PathBuf>,
    common_path: Path,
}

impl ContentRoot {
    /// `common_path` stands for `directory` when another process opens a content, for example
    /// `@SystemContent:/` for the root of the file system with the contents of the system.
    pub fn new(
        file_system: Arc<dyn FileSystem>,
        directory: ams_fs::Path<'_>,
        common_path: Path,
    ) -> Result<Self> {
        Ok(Self {
            file_system: Arc::new(Mutex::new(Some(file_system))),
            directory: Arc::new(directory.to_buf()?),
            common_path,
        })
    }

    pub fn file_system(&self) -> Result<Arc<dyn FileSystem>> {
        self.file_system.lock().clone().ok_or(fs::NOT_MOUNTED)
    }

    /// Closes the file system. All later requests of this and of all clones fail.
    #[doc(alias = "Unmount")]
    pub fn close(&self) {
        *self.file_system.lock() = None;
    }

    /// Returns the path in the file system.
    pub(crate) fn resolve(&self, path: ams_fs::Path<'_>) -> Result<PathBuf> {
        self.directory.as_path().join(path)
    }

    /// Returns the path that the file system service can open.
    #[doc(alias = "ConvertToFsCommonPath")]
    pub(crate) fn common_path(&self, path: ams_fs::Path<'_>) -> Result<Path> {
        let root = self.common_path.as_bytes();
        let path = path.as_bytes();
        let mut buffer = [0; size_of::<Path>()];
        let length = root.len() + path.len();
        let target = buffer.get_mut(..length).ok_or(fs::TOO_LONG_PATH)?;
        target[..root.len()].copy_from_slice(root);
        target[root.len()..].copy_from_slice(path);
        Path::new(target)
    }

    pub(crate) fn open_file(
        &self,
        path: ams_fs::Path<'_>,
        mode: OpenMode,
    ) -> Result<alloc::boxed::Box<dyn File>> {
        self.file_system()?
            .open_file(self.resolve(path)?.as_path(), mode)
    }

    pub(crate) fn has_file(&self, path: ams_fs::Path<'_>) -> Result<bool> {
        ams_fs::has_file(&self.file_system()?, self.resolve(path)?.as_path())
    }

    pub(crate) fn has_directory(&self, path: ams_fs::Path<'_>) -> Result<bool> {
        ams_fs::has_directory(&self.file_system()?, self.resolve(path)?.as_path())
    }

    pub(crate) fn ensure_directory(&self, path: ams_fs::Path<'_>) -> Result {
        ams_fs::ensure_directory(&self.file_system()?, self.resolve(path)?.as_path())
    }

    pub(crate) fn ensure_parent_directory(&self, path: ams_fs::Path<'_>) -> Result {
        files::ensure_parent_directory(&self.file_system()?, self.resolve(path)?.as_path())
    }

    pub(crate) fn clean_directory(&self, path: ams_fs::Path<'_>) -> Result {
        files::clean_directory(&self.file_system()?, self.resolve(path)?.as_path())
    }

    pub(crate) fn rename_file(
        &self,
        old_path: ams_fs::Path<'_>,
        new_path: ams_fs::Path<'_>,
    ) -> Result {
        self.file_system()?.rename_file(
            self.resolve(old_path)?.as_path(),
            self.resolve(new_path)?.as_path(),
        )
    }
}

impl fmt::Debug for ContentRoot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContentRoot")
            .field("directory", &self.directory)
            .field("common_path", &self.common_path)
            .finish_non_exhaustive()
    }
}
