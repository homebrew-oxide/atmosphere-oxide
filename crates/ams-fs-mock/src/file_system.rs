// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ams_fs::*;
use ams_results::{Error, Result, fs};

type Bytes = Arc<Mutex<Vec<u8>>>;

/// A file, or nothing for a directory.
type Entry = Option<Bytes>;

#[derive(Debug, Default)]
struct State {
    /// Every path but the root.
    entries: BTreeMap<Vec<u8>, Entry>,
    failure: Option<Error>,
    commits: usize,
}

/// A file system in memory. Its clones have the same files.
#[derive(Clone, Debug, Default)]
pub struct MockFileSystem(Arc<Mutex<State>>);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl MockFileSystem {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces a file, together with the directories above it.
    pub fn add(&self, path: &str, bytes: impl Into<Vec<u8>>) -> &Self {
        let path = PathBuf::fixed(format_args!("{path}")).unwrap();
        let path = path.as_path();
        let mut state = lock(&self.0);
        for directory in path.prefixes().filter(|prefix| prefix.len() < path.len()) {
            if directory != Path::ROOT {
                state.entries.insert(directory.as_bytes().to_vec(), None);
            }
        }
        let bytes = Arc::new(Mutex::new(bytes.into()));
        state.entries.insert(path.as_bytes().to_vec(), Some(bytes));
        drop(state);
        self
    }

    /// Returns the contents of a file.
    pub fn get(&self, path: &str) -> Option<Vec<u8>> {
        let state = lock(&self.0);
        let file = state.entries.get(path.as_bytes())?.as_ref()?;
        Some(lock(file).clone())
    }

    /// Lets all operations fail, or none. This also counts for files that are open.
    pub fn set_failure(&self, failure: Option<Error>) {
        lock(&self.0).failure = failure;
    }

    /// Returns how many commits there were.
    pub fn commit_count(&self) -> usize {
        lock(&self.0).commits
    }

    fn state(&self) -> Result<MutexGuard<'_, State>> {
        let state = lock(&self.0);
        match state.failure {
            Some(error) => Err(error),
            None => Ok(state),
        }
    }

    fn check(&self) -> Result {
        self.state().map(|_| ())
    }

    fn create(&self, path: Path<'_>, entry: Entry) -> Result {
        let mut state = self.state()?;
        let parent = path.prefixes().filter(|prefix| prefix.len() < path.len());
        if parent
            .last()
            .is_some_and(|parent| !state.is_directory(parent))
        {
            return Err(fs::PATH_NOT_FOUND);
        }
        if path == Path::ROOT || state.entries.contains_key(path.as_bytes()) {
            return Err(fs::PATH_ALREADY_EXISTS);
        }
        state.entries.insert(path.as_bytes().to_vec(), entry);
        Ok(())
    }

    fn rename(&self, old: Path<'_>, new: Path<'_>, is_directory: bool) -> Result {
        let mut state = self.state()?;
        if state.find(old)?.is_none() != is_directory {
            return Err(fs::PATH_NOT_FOUND);
        }
        if state.find(new).is_ok() {
            return Err(fs::PATH_ALREADY_EXISTS);
        }
        let entries = std::mem::take(&mut state.entries);
        let renamed = entries.into_iter().map(|(path, entry)| {
            match (path.strip_prefix(old.as_bytes()), is_child(&path, old)) {
                (Some(rest), true) => ([new.as_bytes(), rest].concat(), entry),
                (Some([]), false) => (new.as_bytes().to_vec(), entry),
                _ => (path, entry),
            }
        });
        state.entries = renamed.collect();
        Ok(())
    }
}

/// Returns whether `path` is somewhere below `directory`.
fn is_child(path: &[u8], directory: Path<'_>) -> bool {
    match directory {
        Path::ROOT => true,
        _ => path
            .strip_prefix(directory.as_bytes())
            .is_some_and(|rest| rest.starts_with(b"/")),
    }
}

impl State {
    /// Finds a file, or nothing when the path is a directory.
    fn find(&self, path: Path<'_>) -> Result<Entry> {
        match self.entries.get(path.as_bytes()) {
            _ if path == Path::ROOT => Ok(None),
            Some(entry) => Ok(entry.clone()),
            None => Err(fs::PATH_NOT_FOUND),
        }
    }

    fn is_directory(&self, path: Path<'_>) -> bool {
        self.find(path).is_ok_and(|entry| entry.is_none())
    }

    fn check_directory(&self, path: Path<'_>) -> Result {
        match self.is_directory(path) {
            true => Ok(()),
            false => Err(fs::PATH_NOT_FOUND),
        }
    }
}

impl FileSystem for MockFileSystem {
    fn do_create_file(&self, path: Path<'_>, size: i64, _option: CreateOption) -> Result {
        let bytes = Arc::new(Mutex::new(vec![0; size as usize]));
        self.create(path, Some(bytes))
    }

    fn do_delete_file(&self, path: Path<'_>) -> Result {
        let mut state = self.state()?;
        state.find(path)?.ok_or(fs::PATH_NOT_FOUND)?;
        state.entries.remove(path.as_bytes());
        Ok(())
    }

    fn do_create_directory(&self, path: Path<'_>) -> Result {
        self.create(path, None)
    }

    fn do_delete_directory(&self, path: Path<'_>) -> Result {
        let mut state = self.state()?;
        state.check_directory(path)?;
        if state.entries.keys().any(|child| is_child(child, path)) {
            return Err(fs::DIRECTORY_NOT_EMPTY);
        }
        state.entries.remove(path.as_bytes());
        Ok(())
    }

    fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
        self.do_clean_directory_recursively(path)?;
        self.do_delete_directory(path)
    }

    fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.rename(old_path, new_path, false)
    }

    fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.rename(old_path, new_path, true)
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        Ok(match self.state()?.find(path)? {
            Some(_) => DirectoryEntryType::FILE,
            None => DirectoryEntryType::DIRECTORY,
        })
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        let bytes = self.state()?.find(path)?.ok_or(fs::PATH_NOT_FOUND)?;
        Ok(Box::new(MockFile {
            file_system: self.clone(),
            bytes,
            mode,
        }))
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        let state = self.state()?;
        state.check_directory(path)?;
        let start = if path == Path::ROOT {
            1
        } else {
            path.len() + 1
        };
        let entries = state.entries.iter().filter_map(|(child, entry)| {
            let name = child.get(start..).filter(|_| is_child(child, path))?;
            let (kind, wanted, size) = match entry {
                Some(bytes) => {
                    let size = lock(bytes).len() as i64;
                    (DirectoryEntryType::FILE, OpenDirectoryMode::FILE, size)
                }
                None => (
                    DirectoryEntryType::DIRECTORY,
                    OpenDirectoryMode::DIRECTORY,
                    0,
                ),
            };
            let is_wanted = !name.contains(&b'/') && mode.contains(wanted);
            is_wanted.then(|| DirectoryEntry::new(name, kind, size))
        });
        Ok(Box::new(MockDirectory {
            entries: entries.collect(),
            next: Mutex::new(0),
        }))
    }

    fn do_commit(&self) -> Result {
        self.state()?.commits += 1;
        Ok(())
    }

    fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result {
        let mut state = self.state()?;
        state.check_directory(path)?;
        state.entries.retain(|child, _| !is_child(child, path));
        Ok(())
    }
}

struct MockFile {
    file_system: MockFileSystem,
    bytes: Bytes,
    mode: OpenMode,
}

impl File for MockFile {
    fn do_read(&self, offset: i64, buffer: &mut [u8], _option: ReadOption) -> Result<usize> {
        self.file_system.check()?;
        let size = dry_read(self, offset, buffer.len(), self.mode)?;
        buffer[..size].copy_from_slice(&lock(&self.bytes)[offset as usize..][..size]);
        Ok(size)
    }

    fn do_write(&self, offset: i64, buffer: &[u8], _option: WriteOption) -> Result {
        self.file_system.check()?;
        let end = offset as usize + buffer.len();
        if dry_write(self, offset, buffer.len(), self.mode)? {
            lock(&self.bytes).resize(end, 0);
        }
        lock(&self.bytes)[offset as usize..end].copy_from_slice(buffer);
        Ok(())
    }

    fn do_flush(&self) -> Result {
        self.file_system.check()?;
        Ok(())
    }

    fn do_set_size(&self, size: i64) -> Result {
        self.file_system.check()?;
        dry_set_size(self.mode)?;
        lock(&self.bytes).resize(size as usize, 0);
        Ok(())
    }

    fn do_size(&self) -> Result<i64> {
        self.file_system.check()?;
        Ok(lock(&self.bytes).len() as i64)
    }

    fn do_operate_range(
        &self,
        _output: &mut [u8],
        _operation: OperationId,
        _offset: i64,
        _size: i64,
        _input: &[u8],
    ) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }
}

struct MockDirectory {
    entries: Vec<DirectoryEntry>,
    next: Mutex<usize>,
}

impl Directory for MockDirectory {
    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        let mut next = lock(&self.next);
        let rest = &self.entries[*next..];
        let count = rest.len().min(entries.len());
        entries[..count].copy_from_slice(&rest[..count]);
        *next += count;
        Ok(count)
    }

    fn do_entry_count(&self) -> Result<i64> {
        Ok(self.entries.len() as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: CreateOption = CreateOption::empty();

    fn names(file_system: &MockFileSystem, path: &'static str) -> Vec<String> {
        let path = Path::from_static(path);
        let directory = file_system
            .open_directory(path, OpenDirectoryMode::ALL)
            .unwrap();
        let mut entries = [DirectoryEntry::default(); 2];
        let mut names = Vec::new();
        loop {
            let count = directory.read(&mut entries).unwrap();
            if count == 0 {
                return names;
            }
            let read = entries[..count].iter();
            names.extend(read.map(|entry| String::from_utf8(entry.name().to_vec()).unwrap()));
        }
    }

    #[test]
    fn keeps_a_tree_of_files() {
        let file_system = MockFileSystem::new();
        file_system
            .add("/a/b/file", b"text")
            .add("/a/ab", b"")
            .add("/ab", b"");
        assert_eq!(names(&file_system, "/"), ["a", "ab"]);
        assert_eq!(names(&file_system, "/a"), ["ab", "b"]);
        assert_eq!(names(&file_system, "/a/b"), ["file"]);
        let new = Path::from_static("/a/new/file");
        assert_eq!(
            file_system.create_file(new, 1, NONE),
            Err(fs::PATH_NOT_FOUND)
        );

        let (old, new) = (Path::from_static("/a"), Path::from_static("/c"));
        assert_eq!(file_system.rename_file(old, new), Err(fs::PATH_NOT_FOUND));
        file_system.rename_directory(old, new).unwrap();
        assert_eq!(names(&file_system, "/"), ["ab", "c"]);
        assert_eq!(file_system.get("/c/b/file").unwrap(), b"text");
        assert_eq!(
            file_system.delete_directory(new),
            Err(fs::DIRECTORY_NOT_EMPTY)
        );
        file_system.delete_directory_recursively(new).unwrap();
        assert_eq!(names(&file_system, "/"), ["ab"]);
        assert_eq!(file_system.entry_type(new), Err(fs::PATH_NOT_FOUND));
    }

    #[test]
    fn fails_when_told_to() {
        let file_system = MockFileSystem::new();
        let path = Path::from_static("/file");
        file_system.create_file(path, 4, NONE).unwrap();
        assert_eq!(
            file_system.create_file(path, 4, NONE),
            Err(fs::PATH_ALREADY_EXISTS)
        );
        let file = file_system.open_file(path, OpenMode::READ).unwrap();
        file_system.set_failure(Some(fs::TARGET_LOCKED));
        assert_eq!(file.size(), Err(fs::TARGET_LOCKED));
        assert_eq!(file_system.commit(), Err(fs::TARGET_LOCKED));
        file_system.set_failure(None);
        assert_eq!(file.read(1, &mut [0; 8], ReadOption::empty()), Ok(3));
        assert_eq!(file_system.commit_count(), 0);
    }
}
