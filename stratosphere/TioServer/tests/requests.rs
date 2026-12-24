// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A program on a computer that uses the files of the SD card.

use std::collections::VecDeque;
use std::sync::{Arc, PoisonError};

use ams_fs::*;
use ams_fs_client::MountedFileSystem;
use ams_fs_mock::MockFileSystem;
use ams_host_socket::{HostConnection, HostListener, HostSockets};
use ams_os::MessageQueue;
use ams_os::sync::{ConditionVariable, Mutex};
use ams_os::thread::{ThreadOptions, ThreadStorage, sleep};
use ams_results::{Error, Result, fs};
use ams_svc_user::simulation;
use ams_tio_server::*;
use ams_util::TimeSpan;

const CONNECT: u32 = 0;
const DISCONNECT: u32 = 1;
const CREATE_DIRECTORY: u32 = 500;
const DELETE_DIRECTORY: u32 = 501;
const DELETE_DIRECTORY_RECURSIVELY: u32 = 502;
const OPEN_DIRECTORY: u32 = 503;
const CLOSE_DIRECTORY: u32 = 504;
const RENAME_DIRECTORY: u32 = 505;
const CREATE_FILE: u32 = 506;
const DELETE_FILE: u32 = 507;
const OPEN_FILE: u32 = 508;
const FLUSH_FILE: u32 = 509;
const CLOSE_FILE: u32 = 510;
const RENAME_FILE: u32 = 511;
const READ_FILE: u32 = 512;
const WRITE_FILE: u32 = 513;
const GET_ENTRY_TYPE: u32 = 514;
const READ_DIRECTORY: u32 = 515;
const GET_FILE_SIZE: u32 = 516;
const SET_FILE_SIZE: u32 = 517;
const GET_TOTAL_SPACE_SIZE: u32 = 518;
const GET_FREE_SPACE_SIZE: u32 = 519;
const STAT: u32 = 1000;
const LIST_DIRECTORY: u32 = 1001;

const ENTRY_SIZE: usize = 0x310;

/// The SD card, or nothing if mounting it fails.
static CARD: std::sync::Mutex<Option<Card>> = std::sync::Mutex::new(None);

fn set_card(card: Option<Card>) {
    *CARD.lock().unwrap_or_else(PoisonError::into_inner) = card;
}

fn mount() -> Result {
    let card = CARD.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let card = card.ok_or(fs::SD_CARD_ACCESS_FAILED)?;
    ams_fs_client::register(MOUNT_NAME, Box::new(card), None)
}

/// Files in memory with everything that the server asks for.
#[derive(Clone)]
struct Card(MockFileSystem);

impl FileSystem for Card {
    fn do_create_file(&self, path: Path<'_>, size: i64, option: CreateOption) -> Result {
        assert_eq!(option.bits(), 1);
        self.0.do_create_file(path, size, option)
    }

    fn do_delete_file(&self, path: Path<'_>) -> Result {
        self.0.do_delete_file(path)
    }

    fn do_create_directory(&self, path: Path<'_>) -> Result {
        self.0.do_create_directory(path)
    }

    fn do_delete_directory(&self, path: Path<'_>) -> Result {
        self.0.do_delete_directory(path)
    }

    fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
        self.0.do_delete_directory_recursively(path)
    }

    fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.0.do_rename_file(old_path, new_path)
    }

    fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.0.do_rename_directory(old_path, new_path)
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        self.0.do_entry_type(path)
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        match path.as_bytes() {
            b"/locked" => Err(fs::TARGET_LOCKED),
            _ => self.0.do_open_file(path, mode),
        }
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        self.0.do_open_directory(path, mode)
    }

    fn do_commit(&self) -> Result {
        unreachable!()
    }

    fn do_clean_directory_recursively(&self, _path: Path<'_>) -> Result {
        unreachable!()
    }

    fn do_free_space_size(&self, _path: Path<'_>) -> Result<i64> {
        Ok(0x1234)
    }

    fn do_total_space_size(&self, _path: Path<'_>) -> Result<i64> {
        Ok(0x5678_0000_0000)
    }

    fn do_file_time_stamp(&self, _path: Path<'_>) -> Result<FileTimeStamp> {
        Ok(FileTimeStamp::new(1, 2, 3, true))
    }
}

#[derive(Default)]
struct Data {
    to_console: VecDeque<u8>,
    to_computer: VecDeque<u8>,
    is_closed: bool,
}

/// A connection whose data come in pieces.
#[derive(Default)]
struct Pipe {
    data: Mutex<Data>,
    changed: ConditionVariable,
}

const PIECE_SIZE: usize = 0x7001;

impl Pipe {
    fn read(&self, buffer: &mut [u8], source: fn(&mut Data) -> &mut VecDeque<u8>) -> usize {
        let mut data = self.data.lock();
        while source(&mut data).is_empty() && !data.is_closed {
            self.changed.wait(&mut data);
        }
        let source = source(&mut data);
        let size = source.len().min(buffer.len()).min(PIECE_SIZE);
        for (to, from) in buffer.iter_mut().zip(source.drain(..size)) {
            *to = from;
        }
        size
    }

    fn close(&self) {
        self.data.lock().is_closed = true;
        self.changed.notify_all();
    }
}

impl HostConnection for Pipe {
    fn send(&self, bytes: &[u8]) -> Option<usize> {
        let mut data = self.data.lock();
        if data.is_closed {
            return None;
        }
        let size = bytes.len().min(PIECE_SIZE);
        data.to_computer.extend(&bytes[..size]);
        self.changed.notify_all();
        Some(size)
    }

    fn receive(&self, buffer: &mut [u8]) -> Option<usize> {
        Some(self.read(buffer, |data| &mut data.to_console))
    }

    fn shut_down(&self) {
        self.close();
    }
}

#[derive(Clone)]
struct Port(&'static MessageQueue<Arc<Pipe>, 4>);

impl HostSockets for Port {
    fn bind(&self, port: &str) -> Option<Arc<dyn HostListener>> {
        assert_eq!(port, "iywys@$TioServer_FileServer");
        Some(Arc::new(self.clone()))
    }
}

impl HostListener for Port {
    fn listen(&self) -> bool {
        true
    }

    fn accept(&self) -> Option<Arc<dyn HostConnection>> {
        Some(self.0.receive())
    }

    fn close(&self) {}
}

struct Console {
    server: &'static FileServer,
    port: Port,
    files: MockFileSystem,
}

/// Runs a test on a thread whose stack has room for the buffers.
fn run_with(test: impl FnOnce() + Send) {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().stack_size(0x400_0000);
        let result = thread.spawn_scoped(scope, test).unwrap().join();
        result.unwrap_or_else(|payload| std::panic::resume_unwind(payload));
    });
}

fn run(test: impl FnOnce() + Send) {
    run_with(|| {
        simulation::run(|| {
            test();
            wait_for_unmount();
        })
    });
}

fn run_shuffled(seed: u32, test: impl FnOnce() + Send) {
    run_with(|| {
        simulation::run_shuffled(seed, || {
            test();
            wait_for_unmount();
        })
    });
}

/// The connection is over, so the server closes everything.
fn wait_for_unmount() {
    for _ in 0..100 {
        if MountedFileSystem::new(MOUNT_NAME).is_err() {
            return;
        }
        sleep(TimeSpan::from_millis(1));
    }
    panic!("the SD card stays mounted");
}

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

impl Console {
    #[expect(clippy::large_unopt_stack_frames)]
    fn start() -> Self {
        ams_fs_client::set_enabled_auto_abort(false);
        let files = MockFileSystem::new();
        set_card(Some(Card(files.clone())));

        let server = leak(FileServer::new(leak(RequestBuffers::new()), mount));
        server.set_inserted(true);
        for _ in 0..DISPATCH_THREAD_COUNT {
            let thread = leak(ThreadStorage::<0x8000>::new());
            let options = ThreadOptions::new("dispatch", 16);
            thread.spawn(&options, || server.dispatch()).unwrap();
        }
        let port = Port(leak(MessageQueue::new()));
        let thread = leak(ThreadStorage::<0x8000>::new());
        let options = ThreadOptions::new("server", 16);
        let sockets = port.clone();
        thread
            .spawn(&options, move || server.run(&sockets))
            .unwrap();
        Self {
            server,
            port,
            files,
        }
    }

    fn connect(&self) -> Computer {
        let pipe = Arc::<Pipe>::default();
        self.port.0.send(pipe.clone());
        Computer { pipe, next_id: 100 }
    }

    /// Connects, and mounts the SD card.
    fn mount(&self) -> Computer {
        let mut computer = self.connect();
        computer.call(CONNECT, &[]).unwrap();
        computer
    }
}

/// The program on the computer. The server gets what it wrote before it closed the connection.
struct Computer {
    pipe: Arc<Pipe>,
    next_id: u64,
}

impl Drop for Computer {
    fn drop(&mut self) {
        self.pipe.close();
    }
}

/// Writes numbers and texts one after the other.
macro_rules! body {
    ($($value:expr),*) => {
        [$(&$value.to_le_bytes()[..]),*].concat()
    };
}

fn path(path: &str) -> Vec<u8> {
    [
        &(path.len() as u32 + 1).to_le_bytes(),
        path.as_bytes(),
        &[0],
    ]
    .concat()
}

fn path_and(path: &str, value: u32) -> Vec<u8> {
    let len = path.len() as u32 + 1;
    [&body!(len, value), path.as_bytes(), &[0]].concat()
}

fn paths(old: &str, new: &str) -> Vec<u8> {
    let lens = body!(old.len() as u32 + 1, new.len() as u32 + 1);
    [&lens, old.as_bytes(), &[0], new.as_bytes(), &[0]].concat()
}

fn number(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes.try_into().unwrap())
}

impl Computer {
    fn write(&self, bytes: &[u8]) {
        self.pipe.data.lock().to_console.extend(bytes);
        self.pipe.changed.notify_all();
    }

    fn send(&mut self, kind: u32, body: &[u8]) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.write(&body!(id, kind, body.len() as u32));
        self.write(body);
        id
    }

    fn read(&self, size: usize) -> Option<Vec<u8>> {
        let mut bytes = vec![0; size];
        let mut start = 0;
        while start < size {
            let count = self
                .pipe
                .read(&mut bytes[start..], |data| &mut data.to_computer);
            if count == 0 {
                assert_eq!(start, 0, "the connection ends inside of an answer");
                return None;
            }
            start += count;
        }
        Some(bytes)
    }

    /// Waits for an answer, or for the end of the connection.
    fn receive(&self) -> Option<(u64, std::result::Result<Vec<u8>, u32>)> {
        let header = self.read(0x10)?;
        let result = u32::from_le_bytes(header[8..12].try_into().unwrap());
        let size = u32::from_le_bytes(header[12..].try_into().unwrap());
        let body = self.read(size as usize).unwrap();
        let answer = if result == 0 {
            Ok(body)
        } else {
            assert_eq!(size, 0);
            Err(result)
        };
        Some((number(&header[..8]), answer))
    }

    fn call(&mut self, kind: u32, body: &[u8]) -> std::result::Result<Vec<u8>, u32> {
        let id = self.send(kind, body);
        let (answered, answer) = self.receive().expect("the connection is over");
        assert_eq!(answered, id);
        answer
    }

    #[track_caller]
    fn succeed(&mut self, kind: u32, body: &[u8]) {
        assert_eq!(self.call(kind, body), Ok(vec![]));
    }

    #[track_caller]
    fn fail(&mut self, kind: u32, body: &[u8], error: impl Into<Error>) {
        assert_eq!(self.call(kind, body), Err(error.into().raw()));
    }

    fn open_file(&mut self, name: &str, mode: u32) -> u64 {
        number(&self.call(OPEN_FILE, &path_and(name, mode)).unwrap())
    }

    /// Checks that the request ends the connection.
    #[track_caller]
    fn assert_refused(mut self, kind: u32, body: &[u8]) {
        self.send(kind, body);
        assert_eq!(self.receive(), None, "{kind} {body:?}");
    }
}

fn description(is_mounted: bool, is_inserted: bool) -> std::result::Result<Vec<u8>, u32> {
    let text = format!(
        "{{\"bufferSize\":1049600, \"sdcardMounted\":{is_mounted}, \
         \"sdcardInserted\":{is_inserted}, \"version\":1}}"
    );
    Ok(text.into_bytes())
}

#[test]
fn the_card_is_mounted_while_the_computer_is_connected() {
    run(|| {
        let console = Console::start();
        console.files.add("/file", *b"data");
        let mut computer = console.connect();
        computer.fail(STAT, &path("sd:/file"), fs::SD_CARD_ACCESS_FAILED);
        assert_eq!(computer.call(CONNECT, &[]), description(true, true));
        assert_eq!(computer.call(CONNECT, &[]), Ok(vec![]));
        computer.call(STAT, &path("sd:/file")).unwrap();
        computer.open_file("sd:/file", 1);

        computer.succeed(DISCONNECT, &[]);
        computer.succeed(DISCONNECT, &[]);
        assert!(MountedFileSystem::new(MOUNT_NAME).is_err());
        computer.fail(STAT, &path("sd:/file"), fs::SD_CARD_ACCESS_FAILED);
        assert_eq!(computer.call(CONNECT, &[]), description(true, true));
        computer.fail(GET_FILE_SIZE, &body!(0_u64), fs::DATA_CORRUPTED);
    });
}

#[test]
fn everything_closes_with_the_connection() {
    for seed in 0..30 {
        run_shuffled(seed, || {
            let console = Console::start();
            console.files.add("/file", *b"data");
            for _ in 0..3 {
                let mut computer = console.connect();
                assert_eq!(computer.call(CONNECT, &[]), description(true, true));
                assert_eq!(computer.open_file("sd:/file", 1), 0);
                let mode = path_and("sd:/", 3);
                assert_eq!(computer.call(OPEN_DIRECTORY, &mode), Ok(vec![0; 8]));
                // The computer does not wait for these answers.
                computer.send(STAT, &path("sd:/file"));
                computer.send(DISCONNECT, &[]);
                computer.send(CONNECT, &[]);
            }
        });
    }
}

#[test]
fn requests_need_a_card() {
    run(|| {
        let console = Console::start();
        console.files.add("/file", *b"data");
        set_card(None);
        let mut computer = console.connect();
        assert_eq!(computer.call(CONNECT, &[]), description(false, true));
        computer.fail(STAT, &path("sd:/file"), fs::SD_CARD_ACCESS_FAILED);
        // Without a card, the server does not even look at requests.
        computer.fail(12345, &[], fs::SD_CARD_ACCESS_FAILED);
        computer.fail(STAT, &[], fs::SD_CARD_ACCESS_FAILED);

        set_card(Some(Card(console.files.clone())));
        assert_eq!(computer.call(CONNECT, &[]), description(true, true));
        computer.open_file("sd:/file", 1);

        console.server.set_inserted(false);
        computer.fail(GET_FILE_SIZE, &body!(0_u64), fs::SD_CARD_ACCESS_FAILED);
        assert!(MountedFileSystem::new(MOUNT_NAME).is_err());
        assert_eq!(computer.call(CONNECT, &[]), description(true, false));
        console.server.set_inserted(true);
        computer.fail(GET_FILE_SIZE, &body!(0_u64), fs::DATA_CORRUPTED);
        computer.call(STAT, &path("sd:/file")).unwrap();
    });
}

#[test]
fn files_can_be_written_and_read() {
    run(|| {
        let console = Console::start();
        let mut computer = console.mount();
        let new = [&body!(5_i64, 13_u32, 1_u32)[..], b"sd:/new file\0"].concat();
        computer.succeed(CREATE_FILE, &new);
        computer.fail(CREATE_FILE, &new, fs::PATH_ALREADY_EXISTS);
        assert_eq!(console.files.get("/new file").unwrap(), [0; 5]);
        computer.fail(OPEN_FILE, &path_and("sd:/other", 1), fs::PATH_NOT_FOUND);
        computer.fail(
            OPEN_FILE,
            &path_and("sd:/new file", 0),
            fs::INVALID_OPEN_MODE,
        );

        // Handles are the first free places.
        assert_eq!(computer.open_file("sd:/new file", 1), 0);
        assert_eq!(computer.open_file("sd:/new file", 7), 1);
        assert_eq!(computer.open_file("sd:/new file", 1), 2);
        computer.succeed(CLOSE_FILE, &body!(0_u64));
        assert_eq!(computer.open_file("sd:/new file", 1), 0);

        // As much as the buffer has room for.
        let large = (0..0x10_03E0)
            .map(|i| (i * 7 / 5) as u8)
            .collect::<Vec<_>>();
        let params = body!(1_u64, 3_i64, large.len() as u64, 1_u32, 0_u32);
        computer.succeed(WRITE_FILE, &[params, large.clone()].concat());
        assert_eq!(
            computer.call(GET_FILE_SIZE, &body!(2_u64)),
            Ok(body!(0x10_03E3_u64))
        );
        let answer = computer.call(READ_FILE, &body!(2_u64, 3_i64, 0x10_03F8_u64, 0_u64));
        assert!(answer.unwrap() == [body!(large.len() as u64), large.clone()].concat());
        assert_eq!(console.files.get("/new file").unwrap()[3..], large);

        computer.succeed(SET_FILE_SIZE, &body!(1_u64, 4_i64));
        computer.succeed(FLUSH_FILE, &body!(1_u64));
        let answer = computer.call(READ_FILE, &body!(2_u64, 0_i64, 100_u64, 0_u64));
        assert_eq!(answer, Ok(body!(4_u64, 0_u8, 0_u8, 0_u8, large[0])));
        let write = body!(0_u64, 0_i64, 1_u64, 0_u64, 0_u8);
        computer.fail(WRITE_FILE, &write, fs::WRITE_NOT_PERMITTED);
        computer.fail(SET_FILE_SIZE, &body!(1_u64, -1_i64), fs::OUT_OF_RANGE);
        computer.fail(
            READ_FILE,
            &body!(2_u64, -1_i64, 1_u64, 0_u64),
            fs::OUT_OF_RANGE,
        );

        for handle in [0, 1, 2_u64] {
            computer.succeed(CLOSE_FILE, &body!(handle));
        }
        computer.succeed(RENAME_FILE, &paths("sd:/new file", "sd:/renamed"));
        assert!(console.files.get("/renamed").is_some());
        computer.succeed(DELETE_FILE, &path("sd:/renamed"));
        assert!(console.files.get("/renamed").is_none());
    });
}

fn entry(name: &str, kind: u8, size: i64) -> Vec<u8> {
    let mut entry = vec![0; ENTRY_SIZE];
    entry[..name.len()].copy_from_slice(name.as_bytes());
    entry[0x304] = kind;
    entry[0x308..].copy_from_slice(&size.to_le_bytes());
    entry
}

#[test]
fn directories_can_be_changed_and_read() {
    run(|| {
        let console = Console::start();
        let mut computer = console.mount();
        computer.succeed(CREATE_DIRECTORY, &path("sd:/a"));
        computer.succeed(CREATE_DIRECTORY, &path("sd:/a/b"));
        console.files.add("/a/c", *b"123");
        computer.fail(DELETE_DIRECTORY, &path("sd:/a"), fs::DIRECTORY_NOT_EMPTY);

        let handle = computer
            .call(OPEN_DIRECTORY, &path_and("sd:/a", 3))
            .unwrap();
        assert_eq!(handle, [0; 8]);
        let answer = computer.call(READ_DIRECTORY, &body!(0_u64, 1_i64));
        assert_eq!(answer, Ok([body!(1_i64), entry("b", 0, 0)].concat()));
        // The most that the buffer has room for.
        let answer = computer.call(READ_DIRECTORY, &body!(0_u64, 1338_i64));
        assert_eq!(answer, Ok([body!(1_i64), entry("c", 1, 3)].concat()));
        let answer = computer.call(READ_DIRECTORY, &body!(0_u64, 1_i64));
        assert_eq!(answer, Ok(body!(0_i64)));
        for count in [1339, i64::MAX, -1, i64::MIN, 0x5_3978_2538_1AC3] {
            computer.fail(READ_DIRECTORY, &body!(0_u64, count), fs::DATA_CORRUPTED);
        }
        computer.succeed(CLOSE_DIRECTORY, &body!(0_u64));
        computer.fail(CLOSE_DIRECTORY, &body!(0_u64), fs::DATA_CORRUPTED);

        let list = [entry("b", 0, 0), entry("c", 1, 3)].concat();
        let header = body!(2_i64, 2 * ENTRY_SIZE as u64);
        let answer = computer.call(LIST_DIRECTORY, &path("sd:/a"));
        assert_eq!(answer, Ok([header, list].concat()));
        let answer = computer.call(LIST_DIRECTORY, &path("sd:/a/b"));
        assert_eq!(answer, Ok(vec![0; 0x10]));
        computer.fail(LIST_DIRECTORY, &path("sd:/x"), fs::PATH_NOT_FOUND);

        computer.succeed(RENAME_DIRECTORY, &paths("sd:/a", "sd:/d"));
        computer.succeed(DELETE_DIRECTORY, &path("sd:/d/b"));
        assert!(console.files.get("/d/c").is_some());
        computer.succeed(DELETE_DIRECTORY_RECURSIVELY, &path("sd:/d"));
        computer.fail(GET_ENTRY_TYPE, &path("sd:/d"), fs::PATH_NOT_FOUND);
    });
}

#[test]
fn long_lists_come_in_parts() {
    for count in [1338_usize, 1339, 3000] {
        run(|| {
            let console = Console::start();
            let mut expected = body!(count as i64, (count * ENTRY_SIZE) as u64);
            for i in 0..count {
                let name = format!("{i:05}");
                expected.extend(entry(&name, 1, i as i64 % 3));
                console.files.add(&format!("/files/{name}"), vec![0; i % 3]);
            }
            let mut computer = console.mount();
            let answer = computer.call(LIST_DIRECTORY, &path("sd:/files"));
            assert!(answer.unwrap() == expected);
            // The next answer starts where it should.
            assert_eq!(computer.call(CONNECT, &[]), Ok(vec![]));
        });
    }
}

#[test]
fn entries_have_types_sizes_and_times() {
    run(|| {
        let console = Console::start();
        console.files.add("/a/file", *b"12345");
        console.files.add("/locked", *b"12345");
        let mut computer = console.mount();
        let directory = path("sd:/a");
        let file = path("sd:/a/file");
        assert_eq!(computer.call(GET_ENTRY_TYPE, &directory), Ok(body!(0_u32)));
        assert_eq!(computer.call(GET_ENTRY_TYPE, &file), Ok(body!(1_u32)));

        assert_eq!(computer.call(STAT, &directory), Ok(vec![0; 0x30]));
        let stat = |size: i64| Ok(body!(1_u64, size, 1_i64, 2_i64, 3_i64, 1_u64));
        assert_eq!(computer.call(STAT, &file), stat(5));
        assert_eq!(computer.call(STAT, &path("sd:/locked")), stat(0));
        computer.fail(STAT, &path("sd:/b"), fs::PATH_NOT_FOUND);

        let root = path("sd:/");
        let total = computer.call(GET_TOTAL_SPACE_SIZE, &root);
        assert_eq!(total, Ok(body!(0x5678_0000_0000_u64)));
        assert_eq!(
            computer.call(GET_FREE_SPACE_SIZE, &root),
            Ok(body!(0x1234_u64))
        );
        computer.fail(GET_FREE_SPACE_SIZE, &path("other:/"), fs::NOT_MOUNTED);
    });
}

#[test]
fn the_number_of_open_entries_is_limited() {
    run(|| {
        let console = Console::start();
        console.files.add("/file", *b"");
        let mut computer = console.mount();
        for i in 0..FILE_COUNT_MAX as u64 {
            assert_eq!(computer.open_file("sd:/file", 1), i);
        }
        computer.fail(OPEN_FILE, &path_and("sd:/file", 1), fs::OPEN_COUNT_LIMIT);
        for i in 0..DIRECTORY_COUNT_MAX as u64 {
            let answer = computer.call(OPEN_DIRECTORY, &path_and("sd:/", 3));
            assert_eq!(answer, Ok(body!(i)));
        }
        computer.fail(OPEN_DIRECTORY, &path_and("sd:/", 3), fs::OPEN_COUNT_LIMIT);
        computer.succeed(CLOSE_FILE, &body!(77_u64));
        assert_eq!(computer.open_file("sd:/file", 1), 77);
        // Everything closes, or the SD card could not be unmounted.
        computer.succeed(DISCONNECT, &[]);
    });
}

#[test]
fn wrong_requests_end_the_connection() {
    run(|| {
        let console = Console::start();
        console.files.add("/file", *b"data");
        let refused = |kind, body: &[u8]| console.mount().assert_refused(kind, body);

        for kind in [2, 499, 520, 999, 1002, u32::MAX] {
            refused(kind, &path("sd:/file"));
        }
        let only_path = [
            CREATE_DIRECTORY,
            DELETE_DIRECTORY,
            DELETE_DIRECTORY_RECURSIVELY,
            DELETE_FILE,
            GET_ENTRY_TYPE,
            GET_TOTAL_SPACE_SIZE,
            GET_FREE_SPACE_SIZE,
            STAT,
            LIST_DIRECTORY,
        ];
        for kind in only_path {
            refused(kind, &[]);
            refused(kind, &[1, 0, 0]);
            refused(kind, b"\x05\0\0\0sd:/");
            refused(kind, b"\x03\0\0\0sd:/");
            refused(kind, b"\xFF\xFF\xFF\xFFsd:/");
        }
        for kind in [OPEN_DIRECTORY, OPEN_FILE] {
            refused(kind, &[1; 7]);
            refused(kind, &body!(1_u32, 1_u32));
            refused(kind, &body!(0_u32, 1_u32, 0_u8));
        }
        for kind in [RENAME_DIRECTORY, RENAME_FILE] {
            refused(kind, &[1; 7]);
            refused(kind, &body!(1_u32, 1_u32, 0_u8));
            refused(kind, &body!(1_u32, 1_u32, 0_u8, 0_u8, 0_u8));
            refused(kind, &body!(u32::MAX, 2_u32, 0_u8));
            refused(kind, &body!(2_u32, u32::MAX, 0_u8));
        }
        refused(CREATE_FILE, &body!(1_i64, 1_u32, 1_u32));
        refused(CREATE_FILE, &body!(1_i64, 1_u32));
        for kind in [CLOSE_DIRECTORY, FLUSH_FILE, CLOSE_FILE, GET_FILE_SIZE] {
            refused(kind, &[0; 7]);
            refused(kind, &[0; 9]);
        }
        for (kind, size) in [
            (READ_FILE, 0x20),
            (READ_DIRECTORY, 0x10),
            (SET_FILE_SIZE, 0x10),
        ] {
            refused(kind, &vec![0; size - 1]);
            refused(kind, &vec![0; size + 1]);
        }
        refused(WRITE_FILE, &body!(0_u64, 0_i64, 2_u64, 0_u64, 0_u8));
        refused(WRITE_FILE, &body!(0_u64, 0_i64, u64::MAX, 0_u64, 0_u8));

        // The body does not fit in the buffer.
        let computer = console.mount();
        computer.write(&body!(1_u64, WRITE_FILE, REQUEST_BUFFER_SIZE as u32 + 1));
        assert_eq!(computer.receive(), None);
        let computer = console.mount();
        computer.write(&body!(1_u64, CONNECT, u32::MAX));
        assert_eq!(computer.receive(), None);
        let mut computer = console.mount();
        computer.call(STAT, &path("sd:/file")).unwrap();
    });
}

#[test]
fn wrong_handles_and_sizes_are_errors() {
    run(|| {
        let console = Console::start();
        console.files.add("/file", *b"data");
        let mut computer = console.mount();
        computer.open_file("sd:/file", 3);
        for handle in [1, 0x7F, 0x80, u64::MAX] {
            for kind in [CLOSE_DIRECTORY, FLUSH_FILE, CLOSE_FILE, GET_FILE_SIZE] {
                computer.fail(kind, &body!(handle), fs::DATA_CORRUPTED);
            }
            for kind in [READ_DIRECTORY, SET_FILE_SIZE] {
                computer.fail(kind, &body!(handle, 0_i64), fs::DATA_CORRUPTED);
            }
            for kind in [READ_FILE, WRITE_FILE] {
                let body = body!(handle, 0_i64, 0_u64, 0_u64);
                computer.fail(kind, &body, fs::DATA_CORRUPTED);
            }
        }
        for size in [
            REQUEST_BUFFER_SIZE as u64 - 7,
            i64::MAX as u64,
            u64::MAX - 7,
            u64::MAX,
        ] {
            let body = body!(0_u64, 0_i64, size, 0_u64);
            computer.fail(READ_FILE, &body, fs::DATA_CORRUPTED);
        }
        // Paths end at the first zero, and the last one is not necessary.
        computer.call(STAT, b"\x08\0\0\0sd:/file").unwrap();
        computer.call(STAT, b"\x0D\0\0\0sd:/file\0more").unwrap();
        computer.fail(STAT, &body!(0_u32), fs::INVALID_MOUNT_NAME);
        let long = path(&format!("sd:/{}", "x".repeat(0x1_0000)));
        computer.fail(STAT, &long, fs::TOO_LONG_PATH);
    });
}

#[test]
fn answers_belong_to_their_requests() {
    for seed in 0..30 {
        run_shuffled(seed, || {
            let console = Console::start();
            console.files.add("/a", vec![0xAA; 0x2_0000]);
            console.files.add("/b", vec![0xBB; 0x3_0000]);
            let mut computer = console.mount();
            assert_eq!(computer.open_file("sd:/a", 1), 0);
            assert_eq!(computer.open_file("sd:/b", 1), 1);
            let mut ids = [0, 1, 0, 0, 1].map(|handle: u64| {
                let params = body!(handle, 0_i64, 0x4_0000_u64, 0_u64);
                (computer.send(READ_FILE, &params), handle)
            });
            for _ in 0..ids.len() {
                let (id, answer) = computer.receive().unwrap();
                let sent = ids.iter_mut().find(|(sent, _)| *sent == id).unwrap();
                let (byte, size) = [(0xAA, 0x2_0000), (0xBB, 0x3_0000)][sent.1 as usize];
                assert!(answer.unwrap() == [body!(size as u64), vec![byte; size]].concat());
                // No ID comes twice.
                sent.0 = 0;
            }
        });
    }
}

#[test]
fn random_requests_do_no_harm() {
    let mut state = 0x1234_5678_u32;
    let mut random = move |limit: u32| {
        state = state.wrapping_mul(0x0019_660D).wrapping_add(0x3C6E_F35F);
        (state >> 8) % limit
    };
    for _ in 0..20 {
        run(|| {
            let console = Console::start();
            console.files.add("/file", *b"data");
            let mut computer = console.mount();
            for _ in 0..200 {
                let kind = match random(10) {
                    0 => 1000 + random(2),
                    1 => random(2),
                    _ => 500 + random(20),
                };
                let mut body = match random(3) {
                    0 => path_and("sd:/file", random(8)),
                    1 => body!(u64::from(random(3)), i64::from(random(9)), 3_u64, 1_u64),
                    _ => path("sd:/file"),
                };
                if random(3) == 0 {
                    let index = random(body.len() as u32) as usize;
                    body[index] = random(0x100) as u8;
                }
                // This option is what the test file system expects.
                if kind == CREATE_FILE {
                    body = [body!(7_i64, 5_u32, 1_u32), b"sd:/x".to_vec()].concat();
                }
                computer.send(kind, &body);
                if computer.receive().is_none() {
                    computer = console.mount();
                }
            }
        });
    }
}
