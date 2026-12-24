// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A file system in memory that can fail and that forgets changes without a commit.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use ams_fs::*;
use ams_results::{Error, Result, fs};

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Directory,
    File(Vec<u8>),
}

type Nodes = BTreeMap<String, Node>;

#[derive(Debug, Default)]
struct State {
    nodes: Nodes,
    committed: Nodes,
    /// How many changes still work, and the error after them.
    failure: Option<(usize, Error)>,
    changes: usize,
    flushes: usize,
}

impl State {
    fn change(&mut self) -> Result {
        match &mut self.failure {
            Some((0, error)) => return Err(*error),
            Some((left, _)) => *left -= 1,
            None => {}
        }
        self.changes += 1;
        Ok(())
    }

    fn file(&mut self, path: &str) -> Result<&mut Vec<u8>> {
        match self.nodes.get_mut(path) {
            Some(Node::File(data)) => Ok(data),
            _ => Err(fs::PATH_NOT_FOUND),
        }
    }

    fn insert(&mut self, path: String, node: Node) -> Result {
        let parent = match path.rsplit_once('/').unwrap().0 {
            "" => "/",
            parent => parent,
        };
        if self.nodes.get(parent) != Some(&Node::Directory) {
            return Err(fs::PATH_NOT_FOUND);
        }
        if self.nodes.contains_key(&path) {
            return Err(fs::PATH_ALREADY_EXISTS);
        }
        self.change()?;
        self.nodes.insert(path, node);
        Ok(())
    }

    fn remove_children(&mut self, path: &str) {
        let prefix = format!("{}/", path.trim_end_matches('/'));
        self.nodes
            .retain(|key, _| key == "/" || !key.starts_with(&prefix));
    }
}

/// Clones have the same files.
#[derive(Clone, Debug)]
pub struct MemoryFileSystem(Arc<Mutex<State>>);

fn text(path: Path<'_>) -> String {
    String::from_utf8(path.as_bytes().to_vec()).unwrap()
}

impl MemoryFileSystem {
    pub fn new() -> Self {
        let nodes = Nodes::from([("/".to_string(), Node::Directory)]);
        Self(Arc::new(Mutex::new(State {
            committed: nodes.clone(),
            nodes,
            ..Default::default()
        })))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    /// Writes a file and creates the directories above it.
    pub fn write(&self, path: &str, data: &[u8]) {
        let mut state = self.state();
        for (index, _) in path.match_indices('/').skip(1) {
            state
                .nodes
                .entry(path[..index].to_string())
                .or_insert(Node::Directory);
        }
        state
            .nodes
            .insert(path.to_string(), Node::File(data.to_vec()));
    }

    pub fn create_directories(&self, path: &str) {
        self.write(&format!("{path}/x"), &[]);
        self.state().nodes.remove(&format!("{path}/x"));
    }

    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.state().file(path).ok().cloned()
    }

    /// Returns the paths of all files.
    pub fn files(&self) -> Vec<String> {
        let state = self.state();
        let files = state
            .nodes
            .iter()
            .filter(|(_, node)| matches!(node, Node::File(_)));
        files.map(|(path, _)| path.clone()).collect()
    }

    /// Lets all changes after the next `count` ones fail.
    pub fn fail_after(&self, count: usize, error: Error) {
        self.state().failure = Some((count, error));
    }

    /// Goes back to the last commit, as after a loss of power, and stops the failures.
    pub fn restart(&self) {
        let mut state = self.state();
        state.nodes = state.committed.clone();
        state.failure = None;
    }

    pub fn stop_failures(&self) {
        self.state().failure = None;
    }

    pub fn changes(&self) -> usize {
        self.state().changes
    }

    pub fn flushes(&self) -> usize {
        self.state().flushes
    }
}

impl Default for MemoryFileSystem {
    fn default() -> Self {
        Self::new()
    }
}

struct MemoryFile {
    file_system: MemoryFileSystem,
    path: String,
    mode: OpenMode,
}

impl File for MemoryFile {
    fn do_read(&self, offset: i64, buffer: &mut [u8], _option: ReadOption) -> Result<usize> {
        let size = dry_read(self, offset, buffer.len(), self.mode)?;
        let mut state = self.file_system.state();
        let data = &state.file(&self.path)?[offset as usize..];
        buffer[..size].copy_from_slice(&data[..size]);
        Ok(size)
    }

    fn do_write(&self, offset: i64, buffer: &[u8], option: WriteOption) -> Result {
        let needs_append = dry_write(self, offset, buffer.len(), self.mode)?;
        let mut state = self.file_system.state();
        state.change()?;
        let data = state.file(&self.path)?;
        let end = offset as usize + buffer.len();
        if needs_append {
            data.resize(end, 0);
        }
        data[offset as usize..end].copy_from_slice(buffer);
        state.flushes += usize::from(option.contains(WriteOption::FLUSH));
        Ok(())
    }

    fn do_flush(&self) -> Result {
        self.file_system.state().flushes += 1;
        Ok(())
    }

    fn do_set_size(&self, size: i64) -> Result {
        dry_set_size(self.mode)?;
        let mut state = self.file_system.state();
        state.change()?;
        state.file(&self.path)?.resize(size as usize, 0);
        Ok(())
    }

    fn do_size(&self) -> Result<i64> {
        Ok(self.file_system.state().file(&self.path)?.len() as i64)
    }

    fn do_operate_range(
        &self,
        _output: &mut [u8],
        _operation: OperationId,
        _offset: i64,
        _size: i64,
        _input: &[u8],
    ) -> Result {
        Ok(())
    }
}

struct MemoryDirectory(Mutex<std::vec::IntoIter<DirectoryEntry>>);

impl Directory for MemoryDirectory {
    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        let mut source = self.0.lock().unwrap();
        let mut count = 0;
        for (target, entry) in entries.iter_mut().zip(&mut *source) {
            *target = entry;
            count += 1;
        }
        Ok(count)
    }

    fn do_entry_count(&self) -> Result<i64> {
        Ok(self.0.lock().unwrap().len() as i64)
    }
}

impl FileSystem for MemoryFileSystem {
    fn do_create_file(&self, path: Path<'_>, size: i64, _option: CreateOption) -> Result {
        let node = Node::File(vec![0; size as usize]);
        self.state().insert(text(path), node)
    }

    fn do_delete_file(&self, path: Path<'_>) -> Result {
        let mut state = self.state();
        state.file(&text(path))?;
        state.change()?;
        state.nodes.remove(&text(path));
        Ok(())
    }

    fn do_create_directory(&self, path: Path<'_>) -> Result {
        self.state().insert(text(path), Node::Directory)
    }

    fn do_delete_directory(&self, _path: Path<'_>) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
        self.do_clean_directory_recursively(path)?;
        self.state().nodes.remove(&text(path));
        Ok(())
    }

    fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        let mut state = self.state();
        let data = state.file(&text(old_path))?.clone();
        state.insert(text(new_path), Node::File(data))?;
        state.nodes.remove(&text(old_path));
        Ok(())
    }

    fn do_rename_directory(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        match self.state().nodes.get(&text(path)) {
            Some(Node::Directory) => Ok(DirectoryEntryType::DIRECTORY),
            Some(Node::File(_)) => Ok(DirectoryEntryType::FILE),
            None => Err(fs::PATH_NOT_FOUND),
        }
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        self.state().file(&text(path))?;
        Ok(Box::new(MemoryFile {
            file_system: self.clone(),
            path: text(path),
            mode,
        }))
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        let state = self.state();
        if state.nodes.get(&text(path)) != Some(&Node::Directory) {
            return Err(fs::PATH_NOT_FOUND);
        }
        let prefix = format!("{}/", text(path).trim_end_matches('/'));
        let entries: Vec<_> = state
            .nodes
            .iter()
            .filter_map(|(path, node)| {
                let name = path.strip_prefix(&prefix)?;
                let (kind, size, wanted) = match node {
                    Node::Directory => (
                        DirectoryEntryType::DIRECTORY,
                        0,
                        OpenDirectoryMode::DIRECTORY,
                    ),
                    Node::File(data) => (
                        DirectoryEntryType::FILE,
                        data.len() as i64,
                        OpenDirectoryMode::FILE,
                    ),
                };
                (!name.is_empty() && !name.contains('/') && mode.contains(wanted))
                    .then(|| DirectoryEntry::new(name.as_bytes(), kind, size))
            })
            .collect();
        Ok(Box::new(MemoryDirectory(Mutex::new(entries.into_iter()))))
    }

    fn do_commit(&self) -> Result {
        let mut state = self.state();
        state.change()?;
        state.committed = state.nodes.clone();
        Ok(())
    }

    fn do_free_space_size(&self, _path: Path<'_>) -> Result<i64> {
        Ok(1 << 30)
    }

    fn do_total_space_size(&self, _path: Path<'_>) -> Result<i64> {
        Ok(1 << 32)
    }

    fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result {
        let mut state = self.state();
        if !state.nodes.contains_key(&text(path)) {
            return Err(fs::PATH_NOT_FOUND);
        }
        state.change()?;
        state.remove_children(&text(path));
        Ok(())
    }

    fn do_file_time_stamp(&self, _path: Path<'_>) -> Result<FileTimeStamp> {
        Err(fs::NOT_IMPLEMENTED)
    }

    /// Turns a directory into the file whose pieces are in it.
    fn do_query_entry(
        &self,
        _output: &mut [u8],
        _input: &[u8],
        query: QueryId,
        path: Path<'_>,
    ) -> Result {
        assert_eq!(query, QueryId::SET_CONCATENATION_FILE_ATTRIBUTE);
        let mut state = self.state();
        state.change()?;
        let prefix = format!("{}/", text(path));
        let mut whole = Vec::new();
        for (child, node) in &state.nodes {
            if let Node::File(data) = node
                && child.starts_with(&prefix)
            {
                whole.extend_from_slice(data);
            }
        }
        state.remove_children(&text(path));
        state.nodes.insert(text(path), Node::File(whole));
        Ok(())
    }
}
