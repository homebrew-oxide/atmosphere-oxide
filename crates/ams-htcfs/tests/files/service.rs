// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Programs with files of a computer that a script plays.

use ams_fs::{
    DirectoryEntry, DirectoryEntryType, OpenDirectoryMode, OpenMode, ReadOption, WriteOption,
};
use ams_htcfs::*;
use ams_htclow::ChannelState;
use ams_htclow_mock::*;
use ams_results::{Error, fs, htcfs};
use ams_sf::{DomainObject, Object};
use ams_svc_user::simulation::{run, run_shuffled};
use ams_tma::{
    DeprecatedFileManagerClient, FileManagerClient, IDeprecatedFileManager, IFileManager, Path,
};
use bytemuck::Zeroable;

use crate::script::*;

const CACHE_SIZE: i64 = 0x8000;
const LARGE: usize = 0x2_3456;
const ENTRY_SIZE: usize = size_of::<DirectoryEntry>();

const READ: ReadOption = ReadOption::empty();
const WRITE: WriteOption = WriteOption::empty();

fn path(text: &str) -> Path {
    Path::new(text.as_bytes()).unwrap()
}

fn raw(error: Error) -> i64 {
    error.raw().into()
}

fn pattern(size: usize, factor: usize) -> Vec<u8> {
    (0..size)
        .map(|index| ((index * factor) >> 3) as u8)
        .collect()
}

/// Connects a program. Its files close before the next command.
fn manager(fixture: &Fixture) -> FileManagerClient<DomainObject<'static>> {
    let object = Object::<dyn IFileManager>::from_static(fixture.object);
    let domain = shared(fixture.session(object).into_domain().unwrap());
    FileManagerClient::from(domain.root())
}

#[test]
fn the_lower_version_wins() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client;
        let result = client.file_exists(b"early", true);
        assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
        for (host, version) in [(0, 0), (1, 1), (i16::MAX, 1)] {
            let mut script = fixture.plug_in();
            script.agree(host);
            let program = spawn(|| assert_eq!(client.file_exists(b"a", true), Ok(true)));
            let packet = script.next();
            assert_eq!((packet.version, packet.kind), (version, FILE_EXISTS));
            script.send(&packet.answer(&[0, 0, 1], &[]));
            program.join();
            script.computer.disconnect();
            settle();
            let result = client.file_exists(b"late", true);
            assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
        }
        // Without a version, there are no files until the next computer comes.
        for result in [&[0, -1][..], &[1, 1]] {
            let mut script = fixture.plug_in();
            let packet = script.next();
            script.send(&packet.answer(result, &[]));
            settle();
            let result = client.file_exists(b"a", true);
            assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
            script.computer.disconnect();
            settle();
        }
        let mut script = fixture.plug_in();
        let packet = script.next();
        script.send(&packet.answer(&[0, 1], &[]));
        let packet = script.next();
        script.send(&packet.answer(&[2], &[]));
        settle();
        let result = client.file_exists(b"a", true);
        assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
        fixture.close();
    });
}

#[test]
fn commands_for_paths() {
    run(|| {
        let fixture = fixture!();
        let mut script = fixture.connect();
        let manager = manager(&fixture);
        let program = spawn(move || {
            let a = &path("C:/a");
            let b = &path("C:/bcd");
            assert_eq!(manager.file_exists(a, true), Ok(true));
            assert_eq!(manager.file_exists(a, false), Ok(false));
            assert_eq!(manager.delete_file(a, true), Ok(()));
            assert_eq!(manager.rename_file(a, b, true), Ok(()));
            assert_eq!(manager.get_io_type(a, false), Ok(1));
            assert_eq!(manager.directory_exists(b, true), Ok(true));
            assert_eq!(manager.create_directory(b, false), Ok(()));
            assert_eq!(manager.delete_directory(b, true, false), Ok(()));
            assert_eq!(manager.delete_directory(b, false, true), Ok(()));
            assert_eq!(manager.rename_directory(b, a, false), Ok(()));
            assert_eq!(manager.create_file(a, -5, true), Ok(()));
            assert_eq!(manager.get_file_time_stamp(a, true), Ok((1, 2, u64::MAX)));
            assert_eq!(manager.get_disk_free_space(a), Ok((10, 30, 20)));
            let mut out = [0; 8];
            assert_eq!(manager.get_case_sensitive_path(a, &mut out), Ok(()));
            assert_eq!(&out, b"C:/A\0\0\0\0");
            // The zero needs room too.
            for _ in 0..2 {
                let result = manager.get_case_sensitive_path(a, &mut out[..4]);
                assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
            }
            // Errors of the computer.
            assert_eq!(manager.delete_file(a, true), Err(fs::PATH_NOT_FOUND));
            for error in [
                fs::INTERNAL.error(),
                fs::INTERNAL.error(),
                fs::INTERNAL.error(),
                fs::OPEN_COUNT_LIMIT,
                fs::INTERNAL.error(),
            ] {
                assert_eq!(manager.delete_file(a, true), Err(error));
            }
            // The answer must not have a body.
            assert_eq!(manager.delete_file(a, true), Err(fs::TARGET_NOT_FOUND));

            for bad in [Path::zeroed(), bytemuck::cast([b'a'; 0x301])] {
                let error = Err(htcfs::INVALID_ARGUMENT);
                assert_eq!(manager.delete_file(&bad, true), error);
                assert_eq!(manager.rename_file(a, &bad, true), error);
                assert_eq!(manager.rename_directory(&bad, a, true), error);
            }
            let long = &path(&"l".repeat(0x300));
            assert_eq!(manager.rename_file(long, long, true), Ok(()));
        });
        let ok = &[0, 0][..];
        script.answer_body(FILE_EXISTS, &[1], b"C:/a", &[0, 0, 1], &[]);
        script.answer_body(FILE_EXISTS, &[0], b"C:/a", &[0, 0, 0], &[]);
        script.answer_body(DELETE_FILE, &[1], b"C:/a", ok, &[]);
        script.answer_body(RENAME_FILE, &[4, 6, 1], b"C:/aC:/bcd", ok, &[]);
        script.answer_body(GET_ENTRY_TYPE, &[0], b"C:/a", &[0, 0, 1], &[]);
        script.answer_body(DIRECTORY_EXISTS, &[1], b"C:/bcd", &[0, 0, -1], &[]);
        script.answer_body(CREATE_DIRECTORY, &[0], b"C:/bcd", ok, &[]);
        script.answer_body(DELETE_DIRECTORY, &[1, 0], b"C:/bcd", ok, &[]);
        script.answer_body(DELETE_DIRECTORY, &[0, 1], b"C:/bcd", ok, &[]);
        script.answer_body(RENAME_DIRECTORY, &[6, 4, 0], b"C:/bcdC:/a", ok, &[]);
        script.answer_body(CREATE_FILE, &[-5, 1], b"C:/a", ok, &[]);
        script.answer_body(GET_FILE_TIME_STAMP, &[1], b"C:/a", &[0, 0, 1, 2, -1], &[]);
        script.answer_body(GET_DISK_FREE_SPACE, &[], b"C:/a", &[0, 0, 10, 30, 20], &[]);
        for body in [&b"C:/A"[..], b"C:/A", &[b'x'; 0xE000]] {
            script.answer_body(GET_CASE_SENSITIVE_PATH, &[], b"C:/a", ok, body);
        }
        let result = &[0, raw(fs::PATH_NOT_FOUND)];
        script.answer_body(DELETE_FILE, &[1], b"C:/a", result, &[]);
        for status in [2, 3, 4, 5, 7] {
            let result = &[status, raw(fs::PATH_NOT_FOUND)];
            script.answer_body(DELETE_FILE, &[1], b"C:/a", result, &[]);
        }
        script.answer_body(DELETE_FILE, &[1], b"C:/a", ok, b"body");
        let long = [b'l'; 0x600];
        script.answer_body(RENAME_FILE, &[0x300, 0x300, 1], &long, ok, &[]);
        program.join();
        fixture.close();
    });
}

#[test]
fn old_systems_do_not_care_about_the_case() {
    run(|| {
        let fixture = fixture!();
        let mut script = fixture.connect();
        let object = Object::<dyn IDeprecatedFileManager>::from_static(fixture.object);
        let manager = DeprecatedFileManagerClient::from(shared(fixture.session(object)));
        let program = spawn(move || {
            let a = &path("a");
            let b = &path("b");
            assert_eq!(manager.file_exists(a), Ok(true));
            assert_eq!(manager.delete_file(a), Ok(()));
            assert_eq!(manager.rename_file(a, b), Ok(()));
            assert_eq!(manager.get_io_type(a), Ok(0));
            assert_eq!(manager.directory_exists(b), Ok(true));
            assert_eq!(manager.create_directory(b), Ok(()));
            assert_eq!(manager.delete_directory(b, true), Ok(()));
            assert_eq!(manager.rename_directory(b, a), Ok(()));
            assert_eq!(manager.create_file(a, 5), Ok(()));
            assert_eq!(manager.get_file_time_stamp(a), Ok((3, 0, 0)));
            assert_eq!(manager.get_disk_free_space(a), Ok((3, 0, 0)));
            let mut out = [0; 2];
            assert_eq!(manager.get_case_sensitive_path(a, &mut out), Ok(()));
            assert_eq!(&out, b"A\0");
            let file = manager.open_file(a, OpenMode::READ).unwrap().unwrap();
            assert_eq!(file.get_file_size(), Ok(6));
            let directory = manager
                .open_directory(b, OpenDirectoryMode::ALL)
                .unwrap()
                .unwrap();
            assert_eq!(directory.get_entry_count(), Ok(7));
            // Nobody waits until these are closed.
            drop(file);
            settle();
        });
        let one = &[0, 0, 1][..];
        let three = &[0, 0, 3][..];
        for (kind, params, body, result) in [
            (FILE_EXISTS, &[0][..], &b"a"[..], one),
            (DELETE_FILE, &[0], b"a", &[]),
            (RENAME_FILE, &[1, 1, 0], b"ab", &[]),
            (GET_ENTRY_TYPE, &[0], b"a", &[]),
            (DIRECTORY_EXISTS, &[0], b"b", one),
            (CREATE_DIRECTORY, &[0], b"b", &[]),
            (DELETE_DIRECTORY, &[1, 0], b"b", &[]),
            (RENAME_DIRECTORY, &[1, 1, 0], b"ba", &[]),
            (CREATE_FILE, &[5, 0], b"a", &[]),
            (GET_FILE_TIME_STAMP, &[0], b"a", three),
            (GET_DISK_FREE_SPACE, &[], b"a", three),
        ] {
            script.answer_body(kind, params, body, result, &[]);
        }
        script.answer_body(GET_CASE_SENSITIVE_PATH, &[], b"a", &[], b"A");
        script.answer_body(OPEN_FILE, &[1, 0, CACHE_SIZE], b"a", &[0, 0, 11], &[]);
        script.answer(GET_FILE_SIZE, &[11], &[0, 0, 6], &[]);
        script.answer_body(OPEN_DIRECTORY, &[3, 0], b"b", &[0, 0, 12], &[]);
        script.answer(GET_ENTRY_COUNT, &[12], &[0, 0, 7], &[]);
        script.answer(CLOSE_FILE, &[11], &[], &[]);
        script.answer(CLOSE_DIRECTORY, &[12], &[], &[]);
        program.join();
        fixture.close();
    });
}

#[test]
fn a_file_with_a_cache() {
    run(|| {
        let fixture = fixture!();
        let mut script = fixture.connect();
        let manager = manager(&fixture);
        let program = spawn(move || {
            let f = &path("f");
            let modes = [OpenMode::empty(), OpenMode::ALL, OpenMode::ALLOW_APPEND];
            for mode in modes {
                let result = manager.open_file(f, mode, true);
                assert_eq!(result.unwrap_err(), htcfs::INVALID_ARGUMENT);
            }
            let file = manager
                .open_file(f, OpenMode::READ_WRITE, true)
                .unwrap()
                .unwrap();
            assert_eq!(file.get_file_size(), Ok(100));
            let mut out = [0; 4];
            assert_eq!(file.read_file(6, &mut out, READ), Ok(4));
            assert_eq!(&out, b"6789");
            // Not all of this is there.
            assert_eq!(file.read_file(7, &mut out, READ), Ok(3));
            assert_eq!(&out[..3], b"abc");
            assert_eq!(file.write_file(1, b"xy", WriteOption::FLUSH), Ok(()));
            assert_eq!(file.get_file_size(), Ok(101));
            assert_eq!(file.read_file(0, &mut out[..1], READ), Ok(1));
            assert_eq!(out[0], b'A');

            // The computer sends the start only when a file opens.
            let other = manager
                .open_file(f, OpenMode::WRITE, false)
                .unwrap()
                .unwrap();
            assert_eq!(file.get_file_size(), Ok(102));
            assert_eq!(other.get_file_size(), Ok(3));
            assert_eq!(other.set_file_size(8), Ok(()));
            assert_eq!(other.get_file_size(), Ok(8));
            drop(other);

            assert_eq!(file.flush_file(), Ok(()));
            assert_eq!(file.set_priority_for_file(-1), Ok(()));
            assert_eq!(file.get_priority_for_file(), Ok(-2));
            let error = Err(htcfs::INVALID_ARGUMENT);
            assert_eq!(file.read_file(-1, &mut out, READ), error);
            assert_eq!(file.write_file(-1, &out, WRITE), error.map(drop));
            assert_eq!(file.set_file_size(-1), error.map(drop));
            // More than what fits.
            let result = file.read_file(0, &mut out, READ);
            assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
            let result = file.read_file(0, &mut out, READ);
            assert_eq!(result, Err(fs::PATH_NOT_FOUND));
            assert_eq!(file.read_file(0, &mut [], READ), Ok(0));
            assert_eq!(file.write_file(0, &[], WRITE), Ok(()));
        });
        let ok = &[0, 0][..];
        let result = &[0, 0, 4, 1, 100];
        script.answer_body(OPEN_FILE, &[7, 1, CACHE_SIZE], b"f", result, b"0123456789");
        script.answer(READ_FILE, &[4, 7, 4], ok, b"abc");
        script.answer_body(WRITE_FILE, &[4, 1, 1], b"xy", ok, &[]);
        script.answer(GET_FILE_SIZE, &[4], &[0, 0, 101], &[]);
        script.answer(READ_FILE, &[4, 0, 1], ok, b"A");
        let result = &[0, 0, 5, 1, 3];
        script.answer_body(OPEN_FILE, &[6, 0, CACHE_SIZE], b"f", result, b"123");
        script.answer(GET_FILE_SIZE, &[4], &[0, 0, 102], &[]);
        script.answer(SET_FILE_SIZE, &[5, 8], ok, &[]);
        script.answer(GET_FILE_SIZE, &[5], &[0, 0, 8], &[]);
        script.answer(CLOSE_FILE, &[5], ok, &[]);
        script.answer(FLUSH_FILE, &[4], ok, &[]);
        script.answer(SET_PRIORITY_FOR_FILE, &[4, -1], &[0], &[]);
        script.answer(GET_PRIORITY_FOR_FILE, &[4], &[0, -2], &[]);
        script.answer(READ_FILE, &[4, 0, 4], ok, b"12345");
        let result = &[0, raw(fs::PATH_NOT_FOUND)];
        script.answer(READ_FILE, &[4, 0, 4], result, &[]);
        script.answer(READ_FILE, &[4, 0, 0], ok, &[]);
        script.answer(WRITE_FILE, &[4, 0, 0], ok, &[]);
        script.answer(CLOSE_FILE, &[4], ok, &[]);
        program.join();
        fixture.close();
    });
}

#[test]
fn files_of_all_sizes() {
    run(|| {
        let fixture = fixture!();
        let mut script = fixture.connect();
        let manager = manager(&fixture);
        let data = &*pattern(LARGE, 5).leak();
        let small = &data[..0xDFFF];
        let limit = &data[..0xE000];
        let program = spawn(move || {
            let file = manager.open_file(&path("f"), OpenMode::READ_WRITE, true);
            let file = file.unwrap().unwrap();
            for data in [small, limit, data] {
                assert_eq!(file.write_file(9, data, WriteOption::FLUSH), Ok(()));
                for _ in 0..3 {
                    let mut out = vec![0; data.len()];
                    let size = out.len() as i64;
                    assert_eq!(file.read_file(9, &mut out, READ), Ok(size));
                    assert!(out == data);
                }
            }
            let mut out = vec![0; LARGE];
            // Two times the end of the file comes before.
            assert_eq!(file.read_file(0, &mut out, READ), Ok(5));
            assert_eq!((&out[..5], out[5]), (&data[..5], 0));
            assert_eq!(file.read_file(0, &mut out, READ), Ok(0));
            let missing = Err(fs::TARGET_NOT_FOUND);
            // The number is wrong three times, and then there is not enough data.
            for _ in 0..4 {
                assert_eq!(file.read_file(0, &mut out, READ), missing);
            }
            let error = Err(fs::PATH_NOT_FOUND);
            assert_eq!(file.read_file(0, &mut out, READ), error);
            assert_eq!(file.write_file(0, data, WRITE), error.map(drop));
            let busy = Err(fs::OPEN_COUNT_LIMIT);
            assert_eq!(file.write_file(0, data, WRITE), busy);
            // Everything is still in order.
            assert_eq!(file.get_file_size(), Ok(1));
        });
        let ok = &[0, 0][..];
        let result = &[0, 0, 4];
        script.answer_body(OPEN_FILE, &[7, 1, CACHE_SIZE], b"f", result, &[]);
        script.answer_body(WRITE_FILE, &[4, 1, 9], small, ok, &[]);
        for _ in 0..3 {
            script.answer(READ_FILE, &[4, 9, 0xDFFF], ok, small);
        }
        for data in [limit, data] {
            let size = data.len() as i64;
            let write = script.expect(WRITE_FILE_LARGE, &[4, 1, 9, size, 1], &[]);
            script.send(&write.answer(&[6], &[]));
            assert!(script.computer.read(FILE_DATA, data.len()) == data);
            script.send(&write.answer(ok, &[]));
            for early in [0, 0x1234, data.len()] {
                script.computer.forget(FILE_DATA);
                let read = script.expect(READ_FILE_LARGE, &[4, 9, size, 1], &[]);
                let (first, second) = data.split_at(early);
                script.computer.write_bulk(FILE_DATA, first);
                settle();
                script.send(&read.answer(&[0, 0, size], &[]));
                settle();
                script.computer.write_bulk(FILE_DATA, second);
            }
            script.computer.forget(FILE_DATA);
        }
        let params = [4, 0, LARGE as i64, 1];
        for (count, sent) in [
            (5, 5),
            (0, 0),
            (-1, 0),
            (LARGE as i64 + 1, 0),
            (4, 5),
            (5, 4),
        ] {
            script.computer.forget(FILE_DATA);
            let read = script.expect(READ_FILE_LARGE, &params, &[]);
            script.computer.write_bulk(FILE_DATA, &data[..sent]);
            settle();
            script.send(&read.answer(&[0, 0, count], &[]));
            if sent < count as usize && count == 5 {
                script.computer.refuse(FILE_DATA);
            }
        }
        let error = &[0, raw(fs::PATH_NOT_FOUND)];
        script.computer.forget(FILE_DATA);
        script.answer(READ_FILE_LARGE, &params, error, &[]);
        script.computer.forget(FILE_DATA);
        let write = script.expect(WRITE_FILE_LARGE, &[4, 0, 0, LARGE as i64, 1], &[]);
        script.send(&write.answer(&[6], &[]));
        assert!(script.computer.read(FILE_DATA, LARGE) == data);
        script.send(&write.answer(error, &[]));
        script.answer(WRITE_FILE_LARGE, &[4, 0, 0, LARGE as i64, 1], &[5], &[]);
        script.answer(GET_FILE_SIZE, &[4], &[0, 0, 1], &[]);
        script.answer(CLOSE_FILE, &[4], ok, &[]);
        program.join();
        fixture.close();
    });
}

#[test]
fn directories_of_all_sizes() {
    run(|| {
        let fixture = fixture!();
        let mut script = fixture.connect();
        let manager = manager(&fixture);
        let entries: &'static [DirectoryEntry] = (0..200)
            .map(|index| {
                let name = format!("entry {index}");
                DirectoryEntry::new(name.as_bytes(), DirectoryEntryType::FILE, index)
            })
            .collect::<Vec<_>>()
            .leak();
        let program = spawn(move || {
            let mode = OpenDirectoryMode::FILE | OpenDirectoryMode::NOT_REQUIRE_FILE_SIZE;
            let directory = manager
                .open_directory(&path("d"), mode, true)
                .unwrap()
                .unwrap();
            assert_eq!(directory.get_entry_count(), Ok(200));
            assert_eq!(directory.set_priority_for_directory(3), Ok(()));
            assert_eq!(directory.get_priority_for_directory(), Ok(4));
            for (count, room) in [(2, 5), (73, 73), (74, 74), (190, 200), (0, 100)] {
                let mut out = vec![DirectoryEntry::zeroed(); room];
                assert_eq!(directory.read(&mut out), Ok(count as i64));
                assert!(out[..count] == entries[..count]);
                let rest = &out[count..];
                assert!(rest.iter().all(|entry| *entry == DirectoryEntry::zeroed()));
            }
            let missing = Err(fs::TARGET_NOT_FOUND);
            for room in [2, 2, 2, 100, 100] {
                let mut out = vec![DirectoryEntry::zeroed(); room];
                assert_eq!(directory.read(&mut out), missing);
            }
        });
        let ok = &[0, 0][..];
        let mode = i64::from(i32::MIN) + 2;
        script.answer_body(OPEN_DIRECTORY, &[mode, 1], b"d", &[0, 0, 6], &[]);
        script.answer(GET_ENTRY_COUNT, &[6], &[0, 0, 200], &[]);
        script.answer(SET_PRIORITY_FOR_DIRECTORY, &[6, 3], &[0], &[]);
        script.answer(GET_PRIORITY_FOR_DIRECTORY, &[6], &[0, 4], &[]);
        let bytes: &[u8] = bytemuck::cast_slice(entries);
        for (count, room) in [(2, 5), (73, 73)] {
            // There is always something for every place.
            let mut body = vec![0; room * ENTRY_SIZE];
            body[..count * ENTRY_SIZE].copy_from_slice(&bytes[..count * ENTRY_SIZE]);
            let params = [6, room as i64];
            script.answer(READ_DIRECTORY, &params, &[0, 0, count as i64], &body);
        }
        for (count, room) in [(74, 74), (190, 200), (0, 100)] {
            script.computer.forget(FILE_DATA);
            let params = [6, room, 1];
            let read = script.expect(READ_DIRECTORY_LARGE, &params, &[]);
            script.send(&read.answer(&[0, 0, count], &[]));
            let size = count as usize * ENTRY_SIZE;
            script.computer.write_bulk(FILE_DATA, &bytes[..size]);
        }
        for (count, size) in [(3, 2 * ENTRY_SIZE), (-1, 2 * ENTRY_SIZE), (1, ENTRY_SIZE)] {
            script.answer(READ_DIRECTORY, &[6, 2], &[0, 0, count], &bytes[..size]);
        }
        for count in [101, i64::MIN] {
            script.computer.forget(FILE_DATA);
            script.answer(READ_DIRECTORY_LARGE, &[6, 100, 1], &[0, 0, count], &[]);
        }
        script.answer(CLOSE_DIRECTORY, &[6], ok, &[]);
        program.join();
        fixture.close();
    });
}

#[test]
fn the_working_directory() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client;
        let mut script = fixture.connect();
        let program = spawn(move || {
            assert_eq!(client.working_directory_size(), Ok(7));
            for error in [fs::INTERNAL.error(), fs::INTERNAL.error()] {
                assert_eq!(client.working_directory_size(), Err(error));
            }
        });
        script.answer(GET_WORKING_DIRECTORY_SIZE, &[], &[0, 7], &[]);
        script.answer(GET_WORKING_DIRECTORY_SIZE, &[], &[0, 1 << 31], &[]);
        script.answer(GET_WORKING_DIRECTORY_SIZE, &[], &[3, 7], &[]);
        program.join();
        fixture.close();
    });
}

/// Nobody knows where the next answer starts after these.
#[test]
fn wrong_answers_end_the_connection() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client;
        let changes: [fn(&mut FilePacket); 7] = [
            |packet| packet.protocol = 5,
            |packet| packet.category = 0,
            |packet| packet.kind = DELETE_FILE,
            |packet| packet.version = 0,
            |packet| packet.body_size = -1,
            |packet| packet.body_size = 0xE001,
            |packet| packet.body_size = i64::MAX,
        ];
        for change in changes {
            let mut script = fixture.connect();
            let program = spawn(|| {
                for _ in 0..2 {
                    let result = client.file_exists(b"a", true);
                    assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
                }
            });
            let mut answer = script
                .expect(FILE_EXISTS, &[1], b"a")
                .answer(&[0, 0, 1], &[]);
            change(&mut answer);
            script.send(&answer);
            program.join();
            settle();
            // Channels of services connect once for each connection to a computer.
            let state = fixture.manager.channel(HTCFS).state();
            assert_eq!(state, ChannelState::Unconnectable);
            script.computer.disconnect();
            settle();
        }
        fixture.close();
    });
}

#[test]
fn the_computer_goes_away() {
    for seed in 0..10 {
        run_shuffled(seed, || {
            let fixture = fixture!();
            let mut script = fixture.connect();
            let manager = shared(manager(&fixture));
            let start = |script: &mut Script| {
                let result = &[0, 0, 4, 1, 100];
                script.answer_body(OPEN_FILE, &[1, 1, CACHE_SIZE], b"f", result, b"data");
            };
            let read = |sent: usize| {
                spawn(move || {
                    let file = manager
                        .open_file(&path("f"), OpenMode::READ, true)
                        .unwrap()
                        .unwrap();
                    let mut out = vec![0; LARGE];
                    let result = file.read_file(0, &mut out, READ);
                    assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
                    assert!(out[sent..].iter().all(|byte| *byte == 0));
                    // The cache ends with the connection.
                    let result = file.read_file(0, &mut out[..2], READ);
                    assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
                })
            };
            let params = [4, 0, LARGE as i64, 1];
            for (sent, count) in [(0, None), (100, None), (0x1_0000, Some(LARGE))] {
                let program = read(sent);
                start(&mut script);
                let read = script.expect(READ_FILE_LARGE, &params, &[]);
                script.computer.write_bulk(FILE_DATA, &vec![7; sent]);
                if let Some(count) = count {
                    script.send(&read.answer(&[0, 0, count as i64], &[]));
                }
                script.computer.disconnect();
                program.join();
                settle();
                script = fixture.connect();
            }
            let program = spawn(move || {
                let file = manager
                    .open_file(&path("f"), OpenMode::READ, true)
                    .unwrap()
                    .unwrap();
                let result = file.write_file(0, &[7; LARGE], WRITE);
                assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
            });
            start(&mut script);
            let write = script.expect(WRITE_FILE_LARGE, &[4, 0, 0, LARGE as i64, 1], &[]);
            script.send(&write.answer(&[6], &[]));
            script.computer.read(FILE_DATA, 0x1000);
            script.computer.disconnect();
            program.join();
            settle();

            // The service can also stop first.
            let mut script = fixture.connect();
            let program = spawn(move || {
                let result = manager.file_exists(&path("f"), true);
                assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
            });
            script.expect(FILE_EXISTS, &[1], b"f");
            fixture.client.stop();
            program.join();
            fixture.client.start();
            fixture.close();
        });
    }
}

#[test]
fn only_so_many_files() {
    run(|| {
        let fixture = fixture!();
        let mut script = fixture.connect();
        let manager = manager(&fixture);
        const COUNT: i64 = 62;
        let program = spawn(move || {
            let f = &path("f");
            let open = || manager.open_file(f, OpenMode::READ, true);
            let mut files: Vec<_> = (0..COUNT).map(|_| open().unwrap()).collect();
            assert_eq!(open().unwrap_err(), fs::OPEN_COUNT_LIMIT);
            files.pop();
            files.push(open().unwrap());
            let mode = OpenDirectoryMode::ALL;
            let open = || manager.open_directory(f, mode, true);
            let directories: Vec<_> = (0..COUNT).map(|_| open().unwrap()).collect();
            assert_eq!(open().unwrap_err(), fs::OPEN_COUNT_LIMIT);
            drop(files);
            drop(directories);
        });
        let open = |script: &mut Script, id| {
            let result = &[0, 0, id];
            script.answer_body(OPEN_FILE, &[1, 1, CACHE_SIZE], b"f", result, &[]);
        };
        for id in 0..COUNT + 1 {
            open(&mut script, id);
        }
        script.answer(CLOSE_FILE, &[COUNT], &[], &[]);
        script.answer(CLOSE_FILE, &[COUNT - 1], &[], &[]);
        open(&mut script, COUNT - 1);
        for id in 0..COUNT + 1 {
            script.answer_body(OPEN_DIRECTORY, &[3, 1], b"f", &[0, 0, id], &[]);
        }
        script.answer(CLOSE_DIRECTORY, &[COUNT], &[], &[]);
        for id in 0..COUNT {
            script.answer(CLOSE_FILE, &[id], &[], &[]);
        }
        for id in 0..COUNT {
            script.answer(CLOSE_DIRECTORY, &[id], &[], &[]);
        }
        program.join();
        fixture.close();
    });
}
