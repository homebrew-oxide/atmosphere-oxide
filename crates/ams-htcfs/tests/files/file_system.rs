// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A directory of the computer as a file system.

use ams_fs::*;
use ams_htcfs::*;
use ams_htclow_mock::*;
use ams_results::fs;
use ams_svc_user::simulation::run;

use crate::script::*;

const ALL_WITHOUT_SIZES: i64 = i32::MIN as i64 + 3;

fn path(text: &str) -> Path<'_> {
    Path::fixed(text.as_bytes()).unwrap()
}

#[test]
fn a_directory_of_the_computer() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client;
        let mut script = fixture.connect();
        let program = spawn(move || {
            let files = HostFileSystem::new(client, b"C:/d", true).unwrap();
            files
                .create_file(path("/a"), 9, CreateOption::empty())
                .unwrap();
            files.delete_file(path("/a")).unwrap();
            files.create_directory(path("/b")).unwrap();
            files.delete_directory(path("/b")).unwrap();
            files.delete_directory_recursively(path("/b")).unwrap();
            files.rename_file(path("/a"), path("/b/c")).unwrap();
            files.rename_directory(path("/a"), path("/b")).unwrap();
            let entry_type = files.entry_type(path("/a"));
            assert_eq!(entry_type, Ok(DirectoryEntryType::FILE));
            assert_eq!(files.free_space_size(path("/")), Ok(10));
            assert_eq!(files.total_space_size(path("/")), Ok(30));
            let times = files.file_time_stamp(path("/a")).unwrap();
            assert_eq!((times.create, times.access, times.modify), (1, 2, 3));
            files.commit().unwrap();

            let file = files.open_file(path("/a"), OpenMode::ALL).unwrap();
            assert_eq!(file.size(), Ok(4));
            file.write(4, b"more", WriteOption::empty()).unwrap();
            let mut out = [0; 10];
            assert_eq!(file.read(1, &mut out, ReadOption::empty()), Ok(7));
            assert_eq!(&out, b"atamore\0\0\0");
            file.set_size(3).unwrap();
            file.flush().unwrap();
            drop(file);

            let directory = files.open_directory(path("/b"), OpenDirectoryMode::ALL);
            let directory = directory.unwrap();
            let mut entries = [DirectoryEntry::default(); 3];
            assert_eq!(directory.entry_count(), Ok(1));
            assert_eq!(directory.read(&mut entries), Ok(1));
            assert_eq!(entries[0].name(), b"x");
            drop(directory);

            files.clean_directory_recursively(path("/b")).unwrap();

            let long = format!("/{}", "l".repeat(0x2FC));
            assert_eq!(files.delete_file(path(&long)), Err(fs::TOO_LONG_PATH));
            assert_eq!(
                files.delete_file(path(&long[..0x2FC])),
                Err(fs::PATH_NOT_FOUND)
            );
        });
        for (kind, params, body, result) in [
            (CREATE_FILE, &[9, 1][..], "C:/d/a", &[][..]),
            (DELETE_FILE, &[1], "C:/d/a", &[]),
            (CREATE_DIRECTORY, &[1], "C:/d/b", &[]),
            (DELETE_DIRECTORY, &[0, 1], "C:/d/b", &[]),
            (DELETE_DIRECTORY, &[1, 1], "C:/d/b", &[]),
            (RENAME_FILE, &[6, 8, 1], "C:/d/aC:/d/b/c", &[]),
            (RENAME_DIRECTORY, &[6, 6, 1], "C:/d/aC:/d/b", &[]),
            (GET_ENTRY_TYPE, &[1], "C:/d/a", &[0, 0, 1]),
            (GET_DISK_FREE_SPACE, &[], "C:/d/", &[0, 0, 10, 30, 20]),
            (GET_DISK_FREE_SPACE, &[], "C:/d/", &[0, 0, 10, 30, 20]),
            (GET_FILE_TIME_STAMP, &[1], "C:/d/a", &[0, 0, 1, 2, 3]),
            (OPEN_FILE, &[7, 1, 0x8000], "C:/d/a", &[0, 0, 5]),
        ] {
            script.answer_body(kind, params, body.as_bytes(), result, &[]);
        }
        script.answer(GET_FILE_SIZE, &[5], &[0, 0, 4], &[]);
        script.answer_body(WRITE_FILE, &[5, 0, 4], b"more", &[], &[]);
        script.answer(READ_FILE, &[5, 1, 10], &[], b"atamore");
        script.answer(SET_FILE_SIZE, &[5, 3], &[], &[]);
        script.answer(FLUSH_FILE, &[5], &[], &[]);
        script.answer(CLOSE_FILE, &[5], &[], &[]);

        let open = |script: &mut Script, mode, room, entries: &[DirectoryEntry]| {
            let result = &[0, 0, 6];
            script.answer_body(OPEN_DIRECTORY, &[mode, 1], b"C:/d/b", result, &[]);
            if room == 3 {
                script.answer(GET_ENTRY_COUNT, &[6], &[0, 0, 1], &[]);
            }
            let mut body = entries.to_vec();
            body.resize(room, DirectoryEntry::default());
            let count = entries.len() as i64;
            let body = bytemuck::cast_slice(&body);
            script.answer(READ_DIRECTORY, &[6, room as i64], &[0, 0, count], body);
            script.answer(CLOSE_DIRECTORY, &[6], &[], &[]);
        };
        let file = DirectoryEntry::new(b"x", DirectoryEntryType::FILE, 1);
        let directory = DirectoryEntry::new(b"y", DirectoryEntryType::DIRECTORY, 0);
        open(&mut script, 3, 3, &[file]);
        open(&mut script, ALL_WITHOUT_SIZES, 4, &[file, directory]);
        script.answer_body(DELETE_FILE, &[1], b"C:/d/b/x", &[], &[]);
        script.answer_body(DELETE_DIRECTORY, &[1, 1], b"C:/d/b/y", &[], &[]);
        open(&mut script, ALL_WITHOUT_SIZES, 4, &[]);

        let long = format!("C:/d/{}", "l".repeat(0x2FB));
        let result = &[0, fs::PATH_NOT_FOUND.raw().into()];
        script.answer_body(DELETE_FILE, &[1], long.as_bytes(), result, &[]);
        program.join();
        fixture.close();
    });
}
