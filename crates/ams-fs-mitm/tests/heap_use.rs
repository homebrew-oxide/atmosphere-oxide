// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Measures how much memory a build takes for a large game.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use ams_fs::*;
use ams_fs_mitm::heap::BuildHeap;
use ams_fs_mitm::romfs::{LayeredRomFs, LooseFiles};
use ams_results::{Result, fs};
use common::{Random, Tree, image_of};

/// Counts the bytes in use, and the most that there were.
struct Counter {
    used: AtomicUsize,
    peak: AtomicUsize,
}

#[global_allocator]
static COUNTER: Counter = Counter {
    used: AtomicUsize::new(0),
    peak: AtomicUsize::new(0),
};

// SAFETY: The allocator of the system does everything.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let used = self.used.fetch_add(layout.size(), Relaxed) + layout.size();
        self.peak.fetch_max(used, Relaxed);
        // SAFETY: The caller upholds the contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        self.used.fetch_sub(layout.size(), Relaxed);
        // SAFETY: The caller upholds the contract.
        unsafe { System.dealloc(block, layout) }
    }
}

const DIRECTORIES: usize = 2_000;
const FILES_PER_DIRECTORY: usize = 50;
const FILE_SIZE: i64 = 0x20;

/// Folders with files whose names have 14 to 30 characters.
struct ManyFiles {
    directories: usize,
}

fn directory_name(index: usize) -> String {
    format!("directory_{index:05}")
}

fn file_name(directory: usize, index: usize) -> String {
    let mut name = format!("file_{directory:05}");
    write!(name, "{}_{index:03}.bin", &"_abcdefghijklmno"[..index % 16]).unwrap();
    name
}

struct Listing {
    /// Nothing for the root directory.
    directory: Option<usize>,
    count: usize,
    next: AtomicUsize,
}

impl Directory for Listing {
    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        let start = self.next.load(Relaxed);
        let count = entries.len().min(self.count - start);
        for (index, entry) in (start..).zip(&mut entries[..count]) {
            *entry = match self.directory {
                None => {
                    let name = directory_name(index);
                    DirectoryEntry::new(name.as_bytes(), DirectoryEntryType::DIRECTORY, 0)
                }
                Some(directory) => {
                    let name = file_name(directory, index);
                    DirectoryEntry::new(name.as_bytes(), DirectoryEntryType::FILE, FILE_SIZE)
                }
            };
        }
        self.next.store(start + count, Relaxed);
        Ok(count)
    }

    fn do_entry_count(&self) -> Result<i64> {
        Ok(self.count as i64)
    }
}

struct Zeros;

impl File for Zeros {
    fn do_read(&self, _offset: i64, buffer: &mut [u8], _option: ReadOption) -> Result<usize> {
        buffer.fill(0);
        Ok(buffer.len())
    }

    fn do_write(&self, _offset: i64, _buffer: &[u8], _option: WriteOption) -> Result {
        Ok(())
    }

    fn do_flush(&self) -> Result {
        Ok(())
    }

    fn do_set_size(&self, _size: i64) -> Result {
        Ok(())
    }

    fn do_size(&self) -> Result<i64> {
        Ok(FILE_SIZE)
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

/// A file in memory, with a lock because files are shared.
struct Memory(ams_os::Mutex<Vec<u8>>);

impl File for Memory {
    fn do_read(&self, offset: i64, buffer: &mut [u8], _option: ReadOption) -> Result<usize> {
        buffer.copy_from_slice(&self.0.lock()[offset as usize..][..buffer.len()]);
        Ok(buffer.len())
    }

    fn do_write(&self, offset: i64, buffer: &[u8], _option: WriteOption) -> Result {
        self.0.lock()[offset as usize..][..buffer.len()].copy_from_slice(buffer);
        Ok(())
    }

    fn do_flush(&self) -> Result {
        Ok(())
    }

    fn do_set_size(&self, _size: i64) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_size(&self) -> Result<i64> {
        Ok(self.0.lock().len() as i64)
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

impl FileSystem for ManyFiles {
    fn do_open_file(&self, _path: Path<'_>, _mode: OpenMode) -> Result<Box<dyn File>> {
        Ok(Box::new(Zeros))
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        _mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        let name = path.as_bytes().strip_prefix(b"/romfs/directory_");
        let directory = name.map(|name| str::from_utf8(name).unwrap().parse().unwrap());
        Ok(Box::new(Listing {
            directory,
            count: directory.map_or(self.directories, |_| FILES_PER_DIRECTORY),
            next: AtomicUsize::new(0),
        }))
    }

    fn do_create_file(&self, _path: Path<'_>, _size: i64, _option: CreateOption) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_delete_file(&self, _path: Path<'_>) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_create_directory(&self, _path: Path<'_>) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_delete_directory(&self, _path: Path<'_>) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_delete_directory_recursively(&self, _path: Path<'_>) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_rename_file(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_rename_directory(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_entry_type(&self, _path: Path<'_>) -> Result<DirectoryEntryType> {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_commit(&self) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_clean_directory_recursively(&self, _path: Path<'_>) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }
}

struct Measured {
    image: LayeredRomFs,
    /// The most memory that the build used at once.
    peak: usize,
    /// The memory that stays in use after it.
    lasting: usize,
}

fn build(original: Arc<dyn Storage>, loose_directories: usize) -> Measured {
    let loose = (loose_directories > 0).then(|| LooseFiles {
        file_system: Arc::new(ManyFiles {
            directories: loose_directories,
        }),
        root: PathBuf::fixed(format_args!("/romfs")).unwrap(),
    });
    let mut metadata_size = 0;
    let start = COUNTER.used.load(Relaxed);
    COUNTER.peak.store(start, Relaxed);
    let image = LayeredRomFs::new(
        Box::new(original),
        None,
        loose,
        |size| {
            // This file is not in memory on the console.
            metadata_size = size as usize;
            let bytes = vec![0; metadata_size];
            COUNTER.used.fetch_sub(metadata_size, Relaxed);
            COUNTER.peak.fetch_sub(metadata_size, Relaxed);
            Ok(Box::new(Memory(ams_os::Mutex::new(bytes))))
        },
        &BuildHeap::default(),
    )
    .unwrap();
    let measured = Measured {
        image,
        peak: COUNTER.peak.load(Relaxed) - start,
        lasting: COUNTER.used.load(Relaxed) - start,
    };
    COUNTER.used.fetch_add(metadata_size, Relaxed);
    measured
}

fn dump(name: &str, original: &[u8], loose_directories: usize) {
    let Some(directory) = std::env::var_os("ROMFS_DUMP") else {
        return;
    };
    let directory = std::path::Path::new(&directory).join(name);
    std::fs::create_dir_all(&directory).unwrap();
    let mut lines = String::new();
    for index in 0..loose_directories {
        for file in 0..FILES_PER_DIRECTORY {
            let path = format!("/{}/{}", directory_name(index), file_name(index, file));
            let path: String = path.bytes().map(|byte| format!("{byte:02x}")).collect();
            writeln!(lines, "F 0 {FILE_SIZE} {path}").unwrap();
        }
    }
    std::fs::write(directory.join("tree.txt"), lines).unwrap();
    std::fs::write(directory.join("tree.bin"), [0; FILE_SIZE as usize]).unwrap();
    std::fs::write(directory.join("original.bin"), original).unwrap();
}

#[test]
fn a_hundred_thousand_files_fit_into_the_heap_of_the_program() {
    // All files on the SD card.
    let small = Tree::from([("/file".into(), Some(vec![1]))]);
    let small = image_of(&small, &mut Random::new(0));
    dump("all-loose", &small, DIRECTORIES);
    let loose = build(Arc::new(MemoryStorage::new(small)), DIRECTORIES);
    let mut bytes = vec![0; loose.image.size() as usize];
    loose.image.read(0, &mut bytes).unwrap();

    // All files in the image of the game, and 500 replaced ones.
    dump("large-game", &bytes, 10);
    let game = build(Arc::new(MemoryStorage::new(bytes)), 10);

    let kib = |size: usize| size / 1024;
    println!(
        "all loose: {} KiB, then {} KiB; large game: {} KiB, then {} KiB",
        kib(loose.peak),
        kib(loose.lasting),
        kib(game.peak),
        kib(game.lasting)
    );
    // The program has 12 MiB for everything.
    assert!(loose.peak < 0xA0_0000);
    assert!(loose.lasting < 0x60_0000);
    assert!(game.peak < 0x70_0000);
    assert!(game.lasting < 0x1_0000);
}
