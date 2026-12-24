// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Checks files and directories on the SD card. It needs `fsp-srv`, and works in `sdmc:/test_dir`,
//! which it deletes first and at the end. The last line is `TestFs: ok`.
//!
//! The sections build on the files of the ones before, so the first result that is not the expected
//! one ends the run.

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

extern crate alloc;

use alloc::vec;

use ams_fs::{
    CreateOption, Directory, DirectoryEntry, DirectoryEntryType, File, OpenDirectoryMode, OpenMode,
    ReadOption, WriteOption,
};
use ams_fs_client as fs_client;
use ams_os::{expect_success, fill_random};
use ams_results::{Error, fs};
use ams_test_harness::{Runner, TestProgram, case, check_at, finish, print, require};
use ams_util::KIB;
use bytemuck::Zeroable;

#[cfg(target_os = "horizon")]
#[global_allocator]
static HEAP: ams_mem::StaticHeap<0x4_0000> = ams_mem::StaticHeap::new();

const BUFFER_SIZE: usize = 64 * KIB;

/// A path below the root of the SD card. Upstream puts the tests next to the program, which a
/// console does not have.
macro_rules! path {
    ($path:literal) => {
        concat!("sdmc:/test_dir/", $path)
    };
}

const ROOT: &str = path!("");

/// A result that was not the expected one.
struct Stop;

type Section = Result<(), Stop>;

#[track_caller]
fn unexpected(expression: &str, error: Option<Error>) -> Stop {
    match error {
        Some(error) => print(format_args!(
            "Unexpected result: {expression} gave {:#010x} ({error})",
            error.raw()
        )),
        None => print(format_args!(
            "Unexpected result: {expression} gave 0x00000000"
        )),
    }
    let location = core::panic::Location::caller();
    check_at(false, expression, location.file(), location.line());
    Stop
}

macro_rules! test_try {
    ($expression:expr) => {
        match $expression {
            Ok(value) => value,
            Err(error) => return Err(unexpected(stringify!($expression), Some(error))),
        }
    };
}

macro_rules! test_expect {
    ($expression:expr, $expected:pat) => {
        match $expression.map(drop) {
            Err($expected) => {}
            result => return Err(unexpected(stringify!($expression), result.err())),
        }
    };
}

fn is_file(path: &str) -> Result<bool, Error> {
    fs_client::entry_type(path).map(|kind| kind == DirectoryEntryType::FILE)
}

fn is_directory(path: &str) -> Result<bool, Error> {
    fs_client::entry_type(path).map(|kind| kind == DirectoryEntryType::DIRECTORY)
}

fn create_file(path: &str, size: usize) -> Result<(), Error> {
    fs_client::create_file(path, size as i64, CreateOption::empty())
}

const TREE_DIRECTORIES: [&str; 17] = [
    path!("0/"),
    path!("0/0/"),
    path!("0/0/0/"),
    path!("0/0/0/0/"),
    path!("0/0/0/0/0/"),
    path!("0/0/0/0/0/0/"),
    path!("0/0/0/0/0/0/0/"),
    path!("0/0/0/0/0/0/0/0/"),
    path!("0/0/0/0/0/0/0/0/0/"),
    path!("0/0/0/0/0/0/0/0/0/0/"),
    path!("0/0/0/0/0/0/0/0/0/1/"),
    path!("0/0/0/0/0/0/0/0/0/1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"),
    path!("0/0/0/0/0/0/0/0/0/1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/000/"),
    path!("0/0/0/0/0/0/0/0/0/1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/000/b/"),
    path!("0/0/0/0/0/0/0/0/0/1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/000/b/0/"),
    path!("0/0/0/0/0/0/0/0/0/1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/000/b/0/0/"),
    path!("0/0/0/0/0/0/0/0/0/1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/000/b/0/0/0/"),
];

const TREE_FILES: [&str; 19] = [
    path!("0/x.bin"),
    path!("0/0/x.bin"),
    path!("0/0/0/x.bin"),
    path!("0/0/0/0/x.bin"),
    path!("0/0/0/0/0/x.bin"),
    path!("0/0/0/0/0/0/x.bin"),
    path!("0/0/0/0/0/0/0/x.bin"),
    path!("0/0/0/0/0/0/0/0/x.bin"),
    path!("0/0/0/0/0/0/0/0/0/x.bin"),
    path!("0/0/0/0/0/0/0/0/0/0/x.bin"),
    path!("0/0/0/0/0/0/0/0/0/0/y.bin"),
    path!("0/0/0/0/0/0/0/0/0/0/z.bin"),
    path!("0/0/0/0/0/0/0/0/0/1/x.bin"),
    path!("0/0/0/0/0/0/0/0/0/1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/x.bin"),
    path!("0/0/0/0/0/0/0/0/0/1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/000/x.bin"),
    path!("0/0/0/0/0/0/0/0/0/1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/000/b/x.bin"),
    path!("0/0/0/0/0/0/0/0/0/1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/000/b/0/x.bin"),
    path!("0/0/0/0/0/0/0/0/0/1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/000/b/0/0/x.bin"),
    path!("0/0/0/0/0/0/0/0/0/1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/000/b/0/0/0/x.bin"),
];

fn prepare() -> Section {
    // There may be nothing from an earlier run.
    let _ = fs_client::delete_directory_recursively(ROOT);

    test_expect!(fs_client::entry_type(ROOT), fs::PATH_NOT_FOUND);

    test_try!(fs_client::create_directory(ROOT));

    require!(test_try!(is_directory(ROOT)));
    Ok(())
}

fn create_files() -> Section {
    let file = path!("test_rand.bin");
    test_expect!(fs_client::entry_type(file), fs::PATH_NOT_FOUND);
    test_try!(create_file(file, BUFFER_SIZE));

    require!(test_try!(is_file(file)));

    test_expect!(create_file(file, BUFFER_SIZE), fs::PATH_ALREADY_EXISTS);
    test_expect!(create_file(ROOT, BUFFER_SIZE), fs::PATH_ALREADY_EXISTS);
    test_expect!(
        create_file(path!("aaa/bbb.bin"), BUFFER_SIZE),
        fs::PATH_NOT_FOUND
    );
    Ok(())
}

fn create_directories() -> Section {
    let directory = path!("test_subdir/");
    test_try!(fs_client::create_directory(directory));

    require!(test_try!(is_directory(directory)));

    test_expect!(
        fs_client::create_directory(path!("test_rand.bin")),
        fs::PATH_ALREADY_EXISTS
    );
    test_expect!(fs_client::create_directory(ROOT), fs::PATH_ALREADY_EXISTS);
    test_expect!(
        fs_client::create_directory(path!("aaa/bbb/")),
        fs::PATH_NOT_FOUND
    );
    Ok(())
}

fn delete_files() -> Section {
    let file = path!("tmp_for_delete.bin");
    test_try!(create_file(file, BUFFER_SIZE));
    test_try!(fs_client::delete_file(file));

    test_expect!(fs_client::delete_file(path!("invalid")), fs::PATH_NOT_FOUND);
    test_expect!(
        fs_client::delete_file(path!("test_subdir/")),
        fs::PATH_NOT_FOUND
    );
    Ok(())
}

fn delete_directories() -> Section {
    let directory = path!("tmp_for_delete/");
    let file = path!("tmp_for_delete/tmp_for_delete.bin");
    test_try!(fs_client::create_directory(directory));
    test_try!(fs_client::delete_directory(directory));

    test_expect!(
        fs_client::delete_directory(path!("invalid/")),
        fs::PATH_NOT_FOUND
    );
    test_expect!(
        fs_client::delete_directory(path!("test_rand.bin")),
        fs::PATH_NOT_FOUND
    );

    test_try!(fs_client::create_directory(directory));
    test_try!(create_file(file, BUFFER_SIZE));
    test_expect!(
        fs_client::delete_directory(directory),
        fs::DIRECTORY_NOT_EMPTY
    );
    test_try!(fs_client::delete_file(file));
    test_try!(fs_client::delete_directory(directory));
    Ok(())
}

fn create_tree() -> Section {
    for directory in TREE_DIRECTORIES {
        test_try!(fs_client::create_directory(directory));
    }
    for file in TREE_FILES {
        test_try!(create_file(file, 0));
    }
    Ok(())
}

fn delete_recursively() -> Section {
    create_tree()?;

    test_try!(fs_client::delete_directory_recursively(path!("0/")));

    require!(test_try!(is_directory(ROOT)));

    test_expect!(fs_client::entry_type(path!("0/")), fs::PATH_NOT_FOUND);
    test_expect!(
        fs_client::delete_directory_recursively(path!("invalid/")),
        fs::PATH_NOT_FOUND
    );
    test_expect!(
        fs_client::delete_directory_recursively(path!("test_rand.bin")),
        fs::PATH_NOT_FOUND
    );
    Ok(())
}

fn clean_recursively() -> Section {
    create_tree()?;

    test_try!(fs_client::clean_directory_recursively(path!("0/")));

    require!(test_try!(is_directory(path!("0/"))));

    test_try!(fs_client::delete_directory(path!("0/")));

    test_expect!(
        fs_client::clean_directory_recursively(path!("invalid/")),
        fs::PATH_NOT_FOUND
    );
    test_expect!(
        fs_client::clean_directory_recursively(path!("test_rand.bin")),
        fs::PATH_NOT_FOUND
    );
    Ok(())
}

fn rename_files() -> Section {
    let (a, b) = (path!("a.bin"), path!("b.bin"));
    test_try!(create_file(a, KIB));
    test_try!(fs_client::rename_file(a, b));

    test_expect!(fs_client::entry_type(a), fs::PATH_NOT_FOUND);
    require!(test_try!(is_file(b)));

    test_expect!(
        fs_client::rename_file(path!("invalid"), path!("invalid2")),
        fs::PATH_NOT_FOUND
    );

    test_try!(create_file(a, KIB));
    test_expect!(fs_client::rename_file(a, b), fs::PATH_ALREADY_EXISTS);
    test_expect!(
        fs_client::rename_file(a, path!("test_subdir/")),
        fs::PATH_ALREADY_EXISTS
    );
    test_expect!(
        fs_client::rename_file(path!("test_subdir/"), path!("c.bin")),
        fs::PATH_NOT_FOUND
    );

    require!(test_try!(is_file(a)));
    require!(test_try!(is_directory(path!("test_subdir/"))));
    Ok(())
}

fn rename_directories() -> Section {
    let (a, b) = (path!("dir_a/"), path!("dir_b/"));
    test_try!(fs_client::create_directory(a));
    test_try!(fs_client::rename_directory(a, b));

    test_expect!(fs_client::entry_type(a), fs::PATH_NOT_FOUND);
    require!(test_try!(is_directory(b)));

    test_expect!(
        fs_client::rename_directory(path!("invalid"), path!("invalid2")),
        fs::PATH_NOT_FOUND
    );

    test_try!(fs_client::create_directory(a));
    test_expect!(fs_client::rename_directory(a, b), fs::PATH_ALREADY_EXISTS);
    test_expect!(
        fs_client::rename_directory(a, path!("a.bin")),
        fs::PATH_ALREADY_EXISTS
    );
    test_expect!(
        fs_client::rename_directory(path!("a.bin"), path!("dir_c/")),
        fs::PATH_NOT_FOUND
    );

    require!(test_try!(is_file(path!("a.bin"))));
    require!(test_try!(is_directory(a)));
    Ok(())
}

fn entry_types() -> Section {
    require!(test_try!(is_file(path!("a.bin"))));
    require!(test_try!(is_directory(path!("dir_a/"))));
    test_expect!(fs_client::entry_type(path!("invalid")), fs::PATH_NOT_FOUND);
    Ok(())
}

fn space_sizes() -> Section {
    let free_size = test_try!(fs_client::free_space_size(ROOT));
    require!(free_size > 0);

    let total_size = test_try!(fs_client::total_space_size(ROOT));
    require!(total_size >= free_size);
    Ok(())
}

fn time_stamps() -> Section {
    let timestamp = test_try!(fs_client::file_time_stamp(path!("a.bin")));
    require!(timestamp.create > 0);
    require!(timestamp.access > 0);
    require!(timestamp.modify > 0);
    require!(!timestamp.is_local_time());

    test_expect!(
        fs_client::file_time_stamp(path!("invalid")),
        fs::PATH_NOT_FOUND
    );
    test_expect!(
        fs_client::file_time_stamp(path!("dir_a/")),
        fs::PATH_NOT_FOUND
    );
    Ok(())
}

fn query_entry() -> Section {
    match fs_client::set_concatenation_file_attribute(ROOT) {
        Err(error) if fs::UNSUPPORTED_OPERATION.contains(error) => Ok(()),
        result => Err(unexpected("SetConcatenationFileAttribute", result.err())),
    }
}

fn open(mode: OpenMode) -> Result<fs_client::FileHandle, Error> {
    fs_client::open_file(path!("a.bin"), mode)
}

fn open_files() -> Section {
    let append = OpenMode::READ_WRITE | OpenMode::ALLOW_APPEND;
    drop(test_try!(open(append)));

    test_expect!(
        fs_client::open_file(path!("invalid"), append),
        fs::PATH_NOT_FOUND
    );
    test_expect!(
        fs_client::open_file(path!("dir_a/"), append),
        fs::PATH_NOT_FOUND
    );
    test_expect!(open(OpenMode::from_bits_retain(!0)), fs::INVALID_OPEN_MODE);
    Ok(())
}

fn size_of_file(file: &fs_client::FileHandle) -> Result<usize, Error> {
    file.size().map(|size| size as usize)
}

// Upstream also passes a negative size and a null buffer with a size, which a slice cannot be.
fn read_only(random: &[u8]) -> Section {
    let mut buf = [0; KIB];
    {
        let file = test_try!(open(OpenMode::READ));

        require!(test_try!(size_of_file(&file)) == KIB);
        test_try!(file.read_exact(0, &mut buf));
        test_try!(file.read_exact(0, &mut []));
        test_try!(file.flush());
    }
    {
        let file = test_try!(open(OpenMode::READ));
        test_expect!(file.read_exact(-1, &mut buf), fs::OUT_OF_RANGE);
    }
    {
        let file = test_try!(open(OpenMode::READ));
        test_expect!(
            file.write(0, random, WriteOption::empty()),
            fs::WRITE_NOT_PERMITTED
        );
    }
    {
        let file = test_try!(open(OpenMode::READ));
        test_expect!(file.set_size(2 * KIB as i64), fs::WRITE_NOT_PERMITTED);
    }
    {
        let file = test_try!(open(OpenMode::READ));
        require!(test_try!(size_of_file(&file)) == KIB);
    }
    Ok(())
}

fn write_only() -> Section {
    let mut buf = [0; KIB];
    {
        let file = test_try!(open(OpenMode::WRITE));

        buf.fill(0xCC);
        test_try!(file.write(0, &buf, WriteOption::empty()));
        test_try!(file.flush());
        test_try!(file.write(0, &buf, WriteOption::FLUSH));

        require!(test_try!(size_of_file(&file)) == KIB);

        test_try!(file.set_size(2 * KIB as i64));
        require!(test_try!(size_of_file(&file)) == 2 * KIB);

        test_try!(file.write(KIB as i64, &buf, WriteOption::FLUSH));

        test_try!(file.set_size(KIB as i64));
        require!(test_try!(size_of_file(&file)) == KIB);

        test_try!(file.write(0, &[], WriteOption::FLUSH));
    }
    {
        let file = test_try!(open(OpenMode::WRITE));
        test_expect!(file.write(-1, &buf, WriteOption::empty()), fs::OUT_OF_RANGE);
    }
    {
        let file = test_try!(open(OpenMode::WRITE));
        test_expect!(
            file.write(KIB as i64, &buf, WriteOption::empty()),
            fs::FILE_EXTENSION_WITHOUT_OPEN_MODE_ALLOW_APPEND
        );
    }
    {
        let file = test_try!(open(OpenMode::WRITE));
        test_expect!(file.read_exact(0, &mut buf), fs::READ_NOT_PERMITTED);
    }
    {
        let file = test_try!(open(OpenMode::WRITE | OpenMode::ALLOW_APPEND));

        require!(test_try!(size_of_file(&file)) == KIB);

        for (i, byte) in buf.iter_mut().enumerate() {
            *byte = i as u8;
        }
        test_try!(file.write(KIB as i64, &buf, WriteOption::FLUSH));

        require!(test_try!(size_of_file(&file)) == 2 * KIB);
    }
    persistent_data()
}

fn is_counting(buf: &[u8]) -> bool {
    buf.iter().enumerate().all(|(i, &byte)| byte == i as u8)
}

fn persistent_data() -> Section {
    let mut buf = [0; KIB];
    let file = test_try!(open(OpenMode::READ_WRITE));

    test_try!(file.read_exact(0, &mut buf));
    require!(buf.iter().all(|&byte| byte == 0xCC));

    test_try!(file.read_exact(KIB as i64, &mut buf));
    require!(is_counting(&buf));

    test_try!(file.write(0, &buf, WriteOption::FLUSH));

    test_try!(file.set_size(KIB as i64));

    require!(test_try!(size_of_file(&file)) == KIB);

    test_try!(file.read_exact(0, &mut buf));
    require!(is_counting(&buf));
    Ok(())
}

fn random_data(random: &mut [u8]) -> Section {
    let path = path!("test_rand.bin");
    let mut buf = [0; KIB];
    {
        let file = test_try!(fs_client::open_file(path, OpenMode::WRITE));
        fill_random(random);
        test_try!(file.write(0, random, WriteOption::empty()));
        test_try!(file.flush());
    }
    let file = test_try!(fs_client::open_file(path, OpenMode::READ));
    for _ in 0..1000 {
        let mut offset = [0; 4];
        fill_random(&mut offset);
        let offset = u32::from_le_bytes(offset) as usize % (random.len() - buf.len());

        let count = test_try!(file.read(offset as i64, &mut buf, ReadOption::empty()));
        require!(count == buf.len());
        require!(buf == random[offset..offset + buf.len()]);
    }
    Ok(())
}

const FILE_COUNT: usize = 3;
const DIRECTORY_COUNT: usize = 2;
const ENTRY_COUNT: usize = FILE_COUNT + DIRECTORY_COUNT;

#[derive(Default)]
struct Seen {
    files: [bool; FILE_COUNT],
    directories: [bool; DIRECTORY_COUNT],
}

impl Seen {
    fn entry(&mut self, entry: &DirectoryEntry) {
        let name = entry.name();
        require!(name.len() == 2);
        require!(name[0] == b'f' || name[0] == b'd');
        require!(name[1].is_ascii_digit());
        let number = usize::from(name[1] - b'0');

        let seen = if name[0] == b'f' {
            require!(entry.entry_type() == DirectoryEntryType::FILE);
            match number {
                0 => require!(entry.file_size == 0),
                1 => require!(entry.file_size == KIB as i64),
                2 => require!(entry.file_size == 0x42069),
                _ => {}
            }
            self.files.get_mut(number)
        } else {
            require!(entry.entry_type() == DirectoryEntryType::DIRECTORY);
            self.directories.get_mut(number)
        };
        require!(seen.as_deref() == Some(&false));
        if let Some(seen) = seen {
            *seen = true;
        }
    }
}

/// Reads a whole directory `at_a_time` entries at once, and returns what was there.
fn read_all(mode: OpenDirectoryMode, count: usize, at_a_time: usize) -> Result<Seen, Stop> {
    let mut entries = [DirectoryEntry::zeroed(); 2 * ENTRY_COUNT];
    let mut seen = Seen::default();

    let directory = test_try!(fs_client::open_directory(path!("dir_a/"), mode));

    let entry_count = test_try!(directory.entry_count());
    require!(entry_count == count as i64);

    let mut remaining = count;
    while remaining > 0 {
        let read = test_try!(directory.read(&mut entries[..at_a_time]));
        require!(read <= remaining);
        require!(read == at_a_time.min(remaining));

        for entry in &entries[..read] {
            seen.entry(entry);
        }
        remaining -= read;
    }

    require!(test_try!(directory.read(&mut entries[..at_a_time])) == 0);
    require!(test_try!(directory.entry_count()) == entry_count);
    Ok(seen)
}

fn directories() -> Section {
    let mode = OpenDirectoryMode::ALL | OpenDirectoryMode::NOT_REQUIRE_FILE_SIZE;
    drop(test_try!(fs_client::open_directory(path!("dir_a/"), mode)));

    test_expect!(
        fs_client::open_directory(path!("invalid"), mode),
        fs::PATH_NOT_FOUND
    );
    test_expect!(
        fs_client::open_directory(path!("a.bin"), mode),
        fs::PATH_NOT_FOUND
    );
    test_expect!(
        fs_client::open_directory(path!("dir_a/"), OpenDirectoryMode::from_bits_retain(!0)),
        fs::INVALID_OPEN_MODE
    );

    test_try!(create_file(path!("dir_a/f0"), 0));
    test_try!(create_file(path!("dir_a/f1"), KIB));
    test_try!(create_file(path!("dir_a/f2"), 0x42069));
    test_try!(fs_client::create_directory(path!("dir_a/d0")));
    test_try!(fs_client::create_directory(path!("dir_a/d1")));
    test_try!(create_file(path!("dir_a/d0/file"), 0));
    test_try!(fs_client::create_directory(path!("dir_a/d0/dir/")));

    for (mode, count) in [
        (OpenDirectoryMode::ALL, ENTRY_COUNT),
        (OpenDirectoryMode::FILE, FILE_COUNT),
        (OpenDirectoryMode::DIRECTORY, DIRECTORY_COUNT),
    ] {
        let directory = test_try!(fs_client::open_directory(path!("dir_a/"), mode));
        require!(test_try!(directory.entry_count()) == count as i64);
    }

    for at_a_time in 1..=2 * ENTRY_COUNT {
        let seen = read_all(OpenDirectoryMode::ALL, ENTRY_COUNT, at_a_time)?;
        require!(seen.files == [true; FILE_COUNT]);
        require!(seen.directories == [true; DIRECTORY_COUNT]);

        let seen = read_all(OpenDirectoryMode::FILE, FILE_COUNT, at_a_time)?;
        require!(seen.files == [true; FILE_COUNT]);
        require!(seen.directories == [false; DIRECTORY_COUNT]);

        let seen = read_all(OpenDirectoryMode::DIRECTORY, DIRECTORY_COUNT, at_a_time)?;
        require!(seen.directories == [true; DIRECTORY_COUNT]);
        require!(seen.files == [false; FILE_COUNT]);
    }
    Ok(())
}

fn cleanup() -> Section {
    test_try!(fs_client::delete_directory_recursively(ROOT));
    Ok(())
}

fn run_sections(random: &mut [u8]) -> Section {
    case("Create Test Directory", prepare)?;
    case("Create File", create_files)?;
    case("Create Directory", create_directories)?;
    case("Delete File", delete_files)?;
    case("Delete Directory", delete_directories)?;
    case("Delete Directory Recursively", delete_recursively)?;
    case("Clean Directory Recursively", clean_recursively)?;
    case("Rename File", rename_files)?;
    case("Rename Directory", rename_directories)?;
    case("Get Entry Type", entry_types)?;
    case("Get Free and Total Space Size", space_sizes)?;
    case("Get File Time Stamp", time_stamps)?;
    case("Query Entry", query_entry)?;
    case("Open File", open_files)?;
    case("Read only file is read only", || read_only(random))?;
    case("Write only file is writable but not readable", write_only)?;
    case("File data with a random buffer", || random_data(random))?;
    case("Open Directory", directories)?;
    case("Cleanup", cleanup)
}

struct TestFs;

impl TestProgram for TestFs {
    fn main() {
        fs_client::set_enabled_auto_abort(false);
        fs_client::initialize_for_system();
        expect_success(fs_client::mount_sd_card("sdmc"));

        print(format_args!("Doing FS test!"));
        let mut random = vec![0; BUFFER_SIZE];
        // A section that stopped early is in the list of the failed cases.
        let _ = run_sections(&mut random);
        fs_client::unmount("sdmc");
        print(format_args!("All tests completed!"));
        finish("TestFs");
    }
}

ams_runtime::system_module!(Runner<TestFs>, name = "TestFs");
