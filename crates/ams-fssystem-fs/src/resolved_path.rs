// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;

use ams_fs::{
    CreateOption, Directory, DirectoryEntryType, File, FileSystem, FileTimeStamp,
    OpenDirectoryMode, OpenMode, Path, PathBuf, QueryId,
};
use ams_results::Result;

/// Shows a directory of another file system as if it was all of it.
#[derive(Debug)]
pub struct SubDirectoryFileSystem<F> {
    base: F,
    root: PathBuf,
}

impl<F: FileSystem> SubDirectoryFileSystem<F> {
    pub fn new(base: F, root: Path<'_>) -> Result<Self> {
        Ok(Self {
            base,
            root: root.to_buf()?,
        })
    }

    #[doc(alias = "ResolveFullPath")]
    fn resolve(&self, path: Path<'_>) -> Result<PathBuf> {
        self.root.as_path().join(path)
    }
}

/// Uses another directory for all paths that start with a certain one.
#[derive(Debug)]
pub struct DirectoryRedirectionFileSystem<F> {
    base: F,
    before: PathBuf,
    after: PathBuf,
}

impl<F: FileSystem> DirectoryRedirectionFileSystem<F> {
    /// Turns the start of a path into `after` if it is `before`.
    ///
    /// Only the text counts, as upstream does it. With `/a` for `before` and `/b` for `after`,
    /// `/abc` becomes `/b/bc`.
    #[doc(alias = "InitializeWithFixedPath")]
    pub fn new(base: F, before: Path<'_>, after: Path<'_>) -> Result<Self> {
        Ok(Self {
            base,
            before: before.to_buf()?,
            after: after.to_buf()?,
        })
    }

    fn resolve(&self, path: Path<'_>) -> Result<PathBuf> {
        let Some(rest) = path
            .as_bytes()
            .strip_prefix(self.before.as_path().as_bytes())
        else {
            return path.to_buf();
        };
        let mut full_path = self.after.as_path().to_buf()?;
        full_path.append_child(rest)?;
        Ok(full_path)
    }
}

/// Calls another file system with the result of `resolve` for each path.
macro_rules! resolve_paths {
    ($type:ident) => {
        impl<F: FileSystem> FileSystem for $type<F> {
            fn do_create_file(&self, path: Path<'_>, size: i64, option: CreateOption) -> Result {
                let path = self.resolve(path)?;
                self.base.create_file(path.as_path(), size, option)
            }

            fn do_delete_file(&self, path: Path<'_>) -> Result {
                self.base.delete_file(self.resolve(path)?.as_path())
            }

            fn do_create_directory(&self, path: Path<'_>) -> Result {
                self.base.create_directory(self.resolve(path)?.as_path())
            }

            fn do_delete_directory(&self, path: Path<'_>) -> Result {
                self.base.delete_directory(self.resolve(path)?.as_path())
            }

            fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
                let path = self.resolve(path)?;
                self.base.delete_directory_recursively(path.as_path())
            }

            fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
                let (old_path, new_path) = (self.resolve(old_path)?, self.resolve(new_path)?);
                self.base
                    .rename_file(old_path.as_path(), new_path.as_path())
            }

            fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
                let (old_path, new_path) = (self.resolve(old_path)?, self.resolve(new_path)?);
                self.base
                    .rename_directory(old_path.as_path(), new_path.as_path())
            }

            fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
                self.base.entry_type(self.resolve(path)?.as_path())
            }

            fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
                self.base.open_file(self.resolve(path)?.as_path(), mode)
            }

            fn do_open_directory(
                &self,
                path: Path<'_>,
                mode: OpenDirectoryMode,
            ) -> Result<Box<dyn Directory>> {
                self.base
                    .open_directory(self.resolve(path)?.as_path(), mode)
            }

            fn do_commit(&self) -> Result {
                self.base.commit()
            }

            fn do_free_space_size(&self, path: Path<'_>) -> Result<i64> {
                self.base.free_space_size(self.resolve(path)?.as_path())
            }

            fn do_total_space_size(&self, path: Path<'_>) -> Result<i64> {
                self.base.total_space_size(self.resolve(path)?.as_path())
            }

            fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result {
                let path = self.resolve(path)?;
                self.base.clean_directory_recursively(path.as_path())
            }

            fn do_file_time_stamp(&self, path: Path<'_>) -> Result<FileTimeStamp> {
                self.base.file_time_stamp(self.resolve(path)?.as_path())
            }

            fn do_query_entry(
                &self,
                output: &mut [u8],
                input: &[u8],
                query: QueryId,
                path: Path<'_>,
            ) -> Result {
                let path = self.resolve(path)?;
                self.base.query_entry(output, input, query, path.as_path())
            }

            fn do_commit_provisionally(&self, counter: i64) -> Result {
                self.base.commit_provisionally(counter)
            }

            fn do_rollback(&self) -> Result {
                self.base.rollback()
            }

            fn do_flush(&self) -> Result {
                self.base.flush()
            }
        }
    };
}

resolve_paths!(SubDirectoryFileSystem);
resolve_paths!(DirectoryRedirectionFileSystem);
