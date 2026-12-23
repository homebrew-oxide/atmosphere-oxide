// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A file system in memory, and a server for it.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use ams_fs::*;
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_results::{Result, fs};
use ams_sf::{ObjectId, ServerManager};

type Bytes = Arc<Mutex<Vec<u8>>>;

enum Node {
    Directory,
    File(Bytes),
}

/// Files and directories in memory.
#[derive(Default)]
pub struct Tree {
    nodes: Mutex<BTreeMap<String, Node>>,
    /// How many of the next operations find corrupted data.
    pub corruptions: Arc<AtomicU32>,
    /// The sizes of all reads and writes.
    pub transfers: Arc<Mutex<Vec<usize>>>,
}

fn check_corruption(corruptions: &AtomicU32) -> Result {
    let left = corruptions.try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
        count.checked_sub(1)
    });
    match left {
        Ok(_) => Err(fs::DATA_CORRUPTED.into()),
        Err(_) => Ok(()),
    }
}

fn text(path: Path<'_>) -> String {
    String::from_utf8(path.as_bytes().to_vec()).unwrap()
}

impl Tree {
    pub fn new() -> Self {
        let tree = Self::default();
        tree.nodes().insert("/".into(), Node::Directory);
        tree
    }

    fn nodes(&self) -> MutexGuard<'_, BTreeMap<String, Node>> {
        self.nodes.lock().unwrap()
    }

    fn check_parent(&self, path: &str) -> Result {
        let parent = match path.rsplit_once('/').unwrap().0 {
            "" => "/",
            parent => parent,
        };
        match self.nodes().get(parent) {
            Some(Node::Directory) => Ok(()),
            _ => Err(fs::PATH_NOT_FOUND),
        }
    }

    fn insert(&self, path: Path<'_>, node: Node) -> Result {
        let path = text(path);
        self.check_parent(&path)?;
        if self.nodes().contains_key(&path) {
            return Err(fs::PATH_ALREADY_EXISTS);
        }
        self.nodes().insert(path, node);
        Ok(())
    }

    fn children(&self, path: &str) -> Vec<String> {
        let prefix = format!("{}/", path.trim_end_matches('/'));
        let nodes = self.nodes();
        let children = nodes.keys().filter(|key| {
            key.strip_prefix(&prefix)
                .is_some_and(|name| !name.is_empty() && !name.contains('/'))
        });
        children.cloned().collect()
    }

    fn rename(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        let (old_path, new_path) = (text(old_path), text(new_path));
        self.check_parent(&new_path)?;
        let mut nodes = self.nodes();
        if nodes.contains_key(&new_path) {
            return Err(fs::PATH_ALREADY_EXISTS);
        }
        let moved: Vec<_> = nodes
            .keys()
            .filter(|key| {
                key.strip_prefix(&old_path)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
            .cloned()
            .collect();
        if moved.is_empty() {
            return Err(fs::PATH_NOT_FOUND);
        }
        for path in moved {
            let node = nodes.remove(&path).unwrap();
            nodes.insert(format!("{new_path}{}", &path[old_path.len()..]), node);
        }
        Ok(())
    }
}

struct TreeFile {
    bytes: Bytes,
    mode: OpenMode,
    corruptions: Arc<AtomicU32>,
    transfers: Arc<Mutex<Vec<usize>>>,
}

impl File for TreeFile {
    fn object_id(&self) -> Option<ObjectId> {
        None
    }

    fn do_read(&self, offset: i64, buffer: &mut [u8], _option: ReadOption) -> Result<usize> {
        check_corruption(&self.corruptions)?;
        let size = dry_read(self, offset, buffer.len(), self.mode)?;
        let offset = offset as usize;
        buffer[..size].copy_from_slice(&self.bytes.lock().unwrap()[offset..offset + size]);
        self.transfers.lock().unwrap().push(size);
        Ok(size)
    }

    fn do_write(&self, offset: i64, buffer: &[u8], option: WriteOption) -> Result {
        let end = offset as usize + buffer.len();
        if dry_write(self, offset, buffer.len(), self.mode)? {
            self.bytes.lock().unwrap().resize(end, 0);
        }
        self.bytes.lock().unwrap()[offset as usize..end].copy_from_slice(buffer);
        self.transfers.lock().unwrap().push(buffer.len());
        match option.contains(WriteOption::FLUSH) {
            true => self.flush(),
            false => Ok(()),
        }
    }

    /// Leaves a zero in the list of transfers.
    fn do_flush(&self) -> Result {
        self.transfers.lock().unwrap().push(0);
        Ok(())
    }

    fn do_set_size(&self, size: i64) -> Result {
        dry_set_size(self.mode)?;
        self.bytes.lock().unwrap().resize(size as usize, 0);
        Ok(())
    }

    fn do_size(&self) -> Result<i64> {
        Ok(self.bytes.lock().unwrap().len() as i64)
    }

    fn do_operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        match operation {
            OperationId::INVALIDATE => Ok(()),
            OperationId::QUERY_RANGE => {
                let mut info = QueryRangeInfo::default();
                info.speed_emulation_types = (offset + size) as i32;
                output.copy_from_slice(bytemuck::bytes_of(&info));
                Ok(())
            }
            _ => {
                output.fill(input.iter().sum());
                Ok(())
            }
        }
    }
}

struct TreeDirectory {
    entries: Mutex<std::vec::IntoIter<DirectoryEntry>>,
    count: usize,
}

impl Directory for TreeDirectory {
    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        let mut source = self.entries.lock().unwrap();
        let mut count = 0;
        for (target, entry) in entries.iter_mut().zip(&mut *source) {
            *target = entry;
            count += 1;
        }
        Ok(count)
    }

    fn do_entry_count(&self) -> Result<i64> {
        Ok(self.count as i64)
    }
}

impl FileSystem for Tree {
    fn do_create_file(&self, path: Path<'_>, size: i64, _option: CreateOption) -> Result {
        let bytes = vec![0; size as usize];
        self.insert(path, Node::File(Arc::new(Mutex::new(bytes))))
    }

    fn do_delete_file(&self, path: Path<'_>) -> Result {
        let mut nodes = self.nodes();
        match nodes.get(&text(path)) {
            Some(Node::File(_)) => nodes.remove(&text(path)),
            _ => return Err(fs::PATH_NOT_FOUND),
        };
        Ok(())
    }

    fn do_create_directory(&self, path: Path<'_>) -> Result {
        self.insert(path, Node::Directory)
    }

    fn do_delete_directory(&self, path: Path<'_>) -> Result {
        if !self.children(&text(path)).is_empty() {
            return Err(fs::DIRECTORY_NOT_EMPTY);
        }
        self.do_delete_directory_recursively(path)
    }

    fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
        self.do_clean_directory_recursively(path)?;
        self.nodes().remove(&text(path));
        Ok(())
    }

    fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.rename(old_path, new_path)
    }

    fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.rename(old_path, new_path)
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        match self.nodes().get(&text(path)) {
            Some(Node::Directory) => Ok(DirectoryEntryType::DIRECTORY),
            Some(Node::File(_)) => Ok(DirectoryEntryType::FILE),
            None => Err(fs::PATH_NOT_FOUND),
        }
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        check_corruption(&self.corruptions)?;
        match self.nodes().get(&text(path)) {
            Some(Node::File(bytes)) => Ok(Box::new(TreeFile {
                bytes: bytes.clone(),
                mode,
                corruptions: self.corruptions.clone(),
                transfers: self.transfers.clone(),
            })),
            _ => Err(fs::PATH_NOT_FOUND),
        }
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        let path = text(path);
        let children = self.children(&path);
        let nodes = self.nodes();
        if !matches!(nodes.get(&path), Some(Node::Directory)) {
            return Err(fs::PATH_NOT_FOUND);
        }
        let entries: Vec<_> = children
            .iter()
            .filter_map(|child| {
                let name = child.rsplit_once('/').unwrap().1.as_bytes();
                let (kind, size, wanted) = match &nodes[child] {
                    Node::Directory => (
                        DirectoryEntryType::DIRECTORY,
                        0,
                        OpenDirectoryMode::DIRECTORY,
                    ),
                    Node::File(bytes) => (
                        DirectoryEntryType::FILE,
                        bytes.lock().unwrap().len() as i64,
                        OpenDirectoryMode::FILE,
                    ),
                };
                mode.contains(wanted)
                    .then(|| DirectoryEntry::new(name, kind, size))
            })
            .collect();
        Ok(Box::new(TreeDirectory {
            count: entries.len(),
            entries: Mutex::new(entries.into_iter()),
        }))
    }

    fn do_commit(&self) -> Result {
        Ok(())
    }

    fn do_free_space_size(&self, path: Path<'_>) -> Result<i64> {
        Ok(path.len() as i64)
    }

    fn do_total_space_size(&self, path: Path<'_>) -> Result<i64> {
        Ok(path.len() as i64 + 0x1000)
    }

    fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result {
        let prefix = format!("{}/", text(path).trim_end_matches('/'));
        if !self.nodes().contains_key(&text(path)) {
            return Err(fs::PATH_NOT_FOUND);
        }
        self.nodes()
            .retain(|key, _| key == "/" || !key.starts_with(&prefix));
        Ok(())
    }

    fn do_file_time_stamp(&self, _path: Path<'_>) -> Result<FileTimeStamp> {
        Ok(FileTimeStamp::new(1, 2, 3, true))
    }

    fn do_query_entry(
        &self,
        output: &mut [u8],
        input: &[u8],
        query: QueryId,
        path: Path<'_>,
    ) -> Result {
        output.fill(input.iter().sum::<u8>() + query.0 as u8 + path.len() as u8);
        Ok(())
    }
}

/// Makes a value live forever, like a static.
pub fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

pub type Server = ServerManager<1, 32, 0x1000, 4, 64>;

/// A server with a thread, which ends together with this value.
pub struct RunningServer {
    pub manager: &'static Server,
    thread: Option<JoinHandle>,
}

impl RunningServer {
    pub fn start() -> Self {
        let manager = shared(Server::new());
        let storage = shared(ThreadStorage::<0x10000>::new());
        let options = ThreadOptions::new("server", 16);
        let thread = storage.spawn(&options, || manager.run()).unwrap();
        Self {
            manager,
            thread: Some(thread),
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.manager.request_stop();
        self.thread.take().unwrap().join();
    }
}
