// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A file system that fails on demand, and small helpers.

#![allow(dead_code)]

#[path = "../../../ams-fssrv-adapters/tests/common/mod.rs"]
mod server;

use std::sync::{Arc, LazyLock, Mutex};

use ams_fs::*;
use ams_fssystem_fs::{
    DirectorySaveDataFileSystem, SaveDataOptions, Visit, iterate_directory_recursively,
};
use ams_results::{Error, Result, fs};
use bytemuck::{Pod, Zeroable};

#[allow(unused_imports)]
pub use server::{RunningServer, Tree, shared};

#[repr(C, align(0x1000))]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Page([u8; 0x1000]);

/// The pool of buffers, which belongs to the whole program.
pub fn initialize_pool() {
    static POOL: LazyLock<()> = LazyLock::new(|| {
        let memory = bytemuck::cast_slice_mut(vec![Page([0; 0x1000]); 0x100].leak());
        ams_fssystem::initialize_buffer_pool(memory).unwrap();
    });
    LazyLock::force(&POOL);
}

pub fn path(path: &'static str) -> Path<'static> {
    Path::from_static(path)
}

pub fn write_file<F: FileSystem + ?Sized>(file_system: &F, path: Path<'_>, bytes: &[u8]) -> Result {
    file_system.create_file(path, bytes.len() as i64, CreateOption::empty())?;
    let file = file_system.open_file(path, OpenMode::WRITE)?;
    file.write(0, bytes, WriteOption::FLUSH)
}

pub fn read_file<F: FileSystem + ?Sized>(file_system: &F, path: Path<'_>) -> Result<Vec<u8>> {
    let file = file_system.open_file(path, OpenMode::READ)?;
    let mut bytes = vec![0; file.size()? as usize];
    let size = file.read(0, &mut bytes, ReadOption::empty())?;
    assert_eq!(size, bytes.len());
    Ok(bytes)
}

pub type Contents = Vec<(String, Option<Vec<u8>>)>;

/// Lists everything in a directory with the bytes of the files.
pub fn contents<F: FileSystem + ?Sized>(file_system: &F, root: Path<'_>) -> Result<Contents> {
    let mut contents = Vec::new();
    iterate_directory_recursively(file_system, root, |visit, path| {
        let bytes = match visit {
            Visit::EnterDirectory(_) => None,
            Visit::ExitDirectory => return Ok(()),
            Visit::File(entry) => {
                let bytes = read_file(file_system, path)?;
                assert_eq!(entry.file_size, bytes.len() as i64);
                Some(bytes)
            }
        };
        let name = str::from_utf8(&path.as_bytes()[root.len()..]).unwrap();
        contents.push((name.trim_start_matches('/').into(), bytes));
        Ok(())
    })?;
    contents.sort();
    Ok(contents)
}

/// Which operations fail.
struct Plan {
    /// How many operations still work.
    before: usize,
    /// How many operations then fail.
    count: usize,
    error: Error,
    done: usize,
}

/// Passes everything on to a [`Tree`], but fails when it is told to.
///
/// A write or a recursive deletion that fails has done a part of its work.
#[derive(Clone)]
pub struct FaultyFileSystem {
    pub tree: Arc<Tree>,
    plan: Arc<Mutex<Plan>>,
}

impl FaultyFileSystem {
    pub fn new(tree: Arc<Tree>) -> Self {
        let plan = Plan {
            before: 0,
            count: 0,
            error: fs::NOT_IMPLEMENTED,
            done: 0,
        };
        Self {
            tree,
            plan: Arc::new(Mutex::new(plan)),
        }
    }

    /// Lets `count` operations fail after `before` others.
    pub fn fail(&self, before: usize, count: usize, error: Error) {
        *self.plan.lock().unwrap() = Plan {
            before,
            count,
            error,
            done: 0,
        };
    }

    /// Returns how many operations there were since the last call of [`fail`](Self::fail).
    pub fn operation_count(&self) -> usize {
        self.plan.lock().unwrap().done
    }

    fn step(&self) -> Result {
        let mut plan = self.plan.lock().unwrap();
        plan.done += 1;
        if (plan.before..plan.before.saturating_add(plan.count)).contains(&(plan.done - 1)) {
            return Err(plan.error);
        }
        Ok(())
    }
}

struct FaultyFile(FaultyFileSystem, Box<dyn File>);

impl File for FaultyFile {
    fn do_read(&self, offset: i64, buffer: &mut [u8], option: ReadOption) -> Result<usize> {
        self.0.step()?;
        self.1.read(offset, buffer, option)
    }

    fn do_write(&self, offset: i64, buffer: &[u8], option: WriteOption) -> Result {
        let result = self.0.step();
        let size = buffer.len() >> u32::from(result.is_err());
        self.1.write(offset, &buffer[..size], option)?;
        result
    }

    fn do_flush(&self) -> Result {
        self.0.step()?;
        self.1.flush()
    }

    fn do_set_size(&self, size: i64) -> Result {
        self.0.step()?;
        self.1.set_size(size)
    }

    fn do_size(&self) -> Result<i64> {
        self.0.step()?;
        self.1.size()
    }

    fn do_operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        self.0.step()?;
        self.1.operate_range(output, operation, offset, size, input)
    }
}

struct FaultyDirectory(FaultyFileSystem, Box<dyn Directory>);

impl Directory for FaultyDirectory {
    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        self.0.step()?;
        self.1.read(entries)
    }

    fn do_entry_count(&self) -> Result<i64> {
        self.0.step()?;
        self.1.entry_count()
    }
}

impl FileSystem for FaultyFileSystem {
    fn do_create_file(&self, path: Path<'_>, size: i64, option: CreateOption) -> Result {
        self.step()?;
        self.tree.create_file(path, size, option)
    }

    fn do_delete_file(&self, path: Path<'_>) -> Result {
        self.step()?;
        self.tree.delete_file(path)
    }

    fn do_create_directory(&self, path: Path<'_>) -> Result {
        self.step()?;
        self.tree.create_directory(path)
    }

    fn do_delete_directory(&self, path: Path<'_>) -> Result {
        self.step()?;
        self.tree.delete_directory(path)
    }

    fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
        if let Err(error) = self.step() {
            // Stops after the first file.
            let _ = iterate_directory_recursively(&*self.tree, path, |visit, path| match visit {
                Visit::File(_) => {
                    self.tree.delete_file(path)?;
                    Err(error)
                }
                _ => Ok(()),
            });
            return Err(error);
        }
        self.tree.delete_directory_recursively(path)
    }

    fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.step()?;
        self.tree.rename_file(old_path, new_path)
    }

    fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.step()?;
        self.tree.rename_directory(old_path, new_path)
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        self.step()?;
        self.tree.entry_type(path)
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        self.step()?;
        let file = self.tree.open_file(path, mode)?;
        Ok(Box::new(FaultyFile(self.clone(), file)))
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        self.step()?;
        let directory = self.tree.open_directory(path, mode)?;
        Ok(Box::new(FaultyDirectory(self.clone(), directory)))
    }

    fn do_commit(&self) -> Result {
        self.step()?;
        self.tree.commit()
    }

    fn do_free_space_size(&self, path: Path<'_>) -> Result<i64> {
        self.step()?;
        self.tree.free_space_size(path)
    }

    fn do_total_space_size(&self, path: Path<'_>) -> Result<i64> {
        self.step()?;
        self.tree.total_space_size(path)
    }

    fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result {
        self.step()?;
        self.tree.clean_directory_recursively(path)
    }
}

pub type SaveData = DirectorySaveDataFileSystem<FaultyFileSystem>;

pub const JOURNALING: SaveDataOptions = SaveDataOptions {
    is_journaling_supported: true,
    is_multi_commit_supported: false,
    is_journaling_enabled: true,
};

pub fn open(base: &FaultyFileSystem) -> Result<SaveData> {
    SaveData::new(base.clone(), JOURNALING)
}

/// Makes save data with one commit and changes behind that. Returns what is in the commit and what
/// is in the working copy.
pub fn changed_save_data() -> (FaultyFileSystem, SaveData, Contents, Contents) {
    let base = FaultyFileSystem::new(Arc::new(Tree::new()));
    let save = open(&base).unwrap();
    save.create_directory(path("/directory")).unwrap();
    save.create_directory(path("/directory/empty")).unwrap();
    write_file(&save, path("/directory/file"), b"old").unwrap();
    write_file(&save, path("/gone"), b"deleted later").unwrap();
    save.commit().unwrap();
    let old = contents(&save, Path::ROOT).unwrap();

    save.delete_file(path("/gone")).unwrap();
    save.delete_file(path("/directory/file")).unwrap();
    write_file(&save, path("/directory/file"), b"new text").unwrap();
    write_file(&save, path("/added"), &[7; 0x1234]).unwrap();
    let new = contents(&save, Path::ROOT).unwrap();
    assert_ne!(old, new);
    (base, save, old, new)
}
