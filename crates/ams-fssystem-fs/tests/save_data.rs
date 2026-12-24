// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Commits of save data, with a failure at every step.

mod common;

use std::sync::Arc;

use ams_fs::*;
use ams_fssystem_fs::SaveDataOptions;
use ams_results::fs;
use common::{
    FaultyFileSystem, SaveData, Tree, changed_save_data, contents, initialize_pool, open, path,
    read_file, write_file,
};

/// Stands for a power failure, after which nothing works.
fn turn_off_after(base: &FaultyFileSystem, operation_count: usize) {
    base.fail(operation_count, usize::MAX, fs::DATA_CORRUPTED.into());
}

fn turn_on(base: &FaultyFileSystem) {
    base.fail(0, 0, fs::NOT_IMPLEMENTED);
}

#[test]
fn changes_need_a_commit() {
    initialize_pool();
    let (base, save, old, new) = changed_save_data();
    assert_eq!(contents(&*base.tree, path("/0")).unwrap(), old);
    assert_eq!(contents(&*base.tree, path("/1")).unwrap(), new);
    save.rollback().unwrap();
    assert_eq!(contents(&save, Path::ROOT).unwrap(), old);

    write_file(&save, path("/lost"), b"").unwrap();
    drop(save);
    let save = open(&base).unwrap();
    assert_eq!(contents(&save, Path::ROOT).unwrap(), old);

    write_file(&save, path("/kept"), b"text").unwrap();
    save.commit().unwrap();
    drop(save);
    let save = open(&base).unwrap();
    assert_eq!(read_file(&save, path("/kept")).unwrap(), b"text");
    assert_eq!(base.tree.entry_type(path("/_")), Err(fs::PATH_NOT_FOUND));
}

#[test]
fn a_commit_that_stops_has_happened_or_not() {
    initialize_pool();
    let operation_count = {
        let (base, save, _, _) = changed_save_data();
        turn_on(&base);
        save.commit().unwrap();
        base.operation_count()
    };
    assert!(operation_count > 20);

    let mut results = Vec::new();
    for stop in 0..operation_count {
        // The next start can stop as well, at any step.
        for next_stop in 0.. {
            let (base, save, old, new) = changed_save_data();
            turn_off_after(&base, stop);
            assert!(save.commit().is_err());
            drop(save);

            turn_off_after(&base, next_stop);
            let is_open = open(&base).is_ok();
            turn_on(&base);
            let save = open(&base).unwrap();

            let found = contents(&save, Path::ROOT).unwrap();
            assert!(found == old || found == new, "{stop} {next_stop} {found:?}");
            assert_eq!(contents(&*base.tree, path("/0")).unwrap(), found);
            save.commit().unwrap();
            assert_eq!(contents(&*base.tree, path("/0")).unwrap(), found);
            if is_open {
                results.push(found == new);
                break;
            }
            // Whether the first start stopped makes no difference.
            assert_eq!(found == new, stop > 0);
        }
    }
    // The commit has happened as soon as the old one is renamed.
    assert_eq!(results.iter().position(|&is_new| is_new), Some(1));
    assert!(results[1..].iter().all(|&is_new| is_new));
}

#[test]
fn a_rollback_finishes_a_failed_commit() {
    initialize_pool();
    for stop in 0..20 {
        let (base, save, old, new) = changed_save_data();
        base.fail(stop, 1, fs::DATA_CORRUPTED.into());
        assert!(save.commit().is_err());
        save.rollback().unwrap();
        let expected = if stop == 0 { &old } else { &new };
        assert_eq!(contents(&save, Path::ROOT).unwrap(), *expected);
        assert_eq!(contents(&*base.tree, path("/0")).unwrap(), *expected);
        save.commit().unwrap();
    }
}

#[test]
fn the_first_start_can_stop() {
    initialize_pool();
    for stop in 0.. {
        let base = FaultyFileSystem::new(Arc::new(Tree::new()));
        turn_off_after(&base, stop);
        let is_open = open(&base).is_ok();
        turn_on(&base);
        let save = open(&base).unwrap();
        assert_eq!(contents(&save, Path::ROOT).unwrap(), []);
        save.commit().unwrap();
        if is_open {
            break;
        }
    }
}

#[test]
fn open_files_stop_a_commit() {
    initialize_pool();
    let (_, save, _, _) = changed_save_data();
    let name = path("/directory/file");
    let reader = save.open_file(name, OpenMode::READ).unwrap();
    let writers = [OpenMode::WRITE, OpenMode::ALL].map(|mode| save.open_file(name, mode).unwrap());
    assert_eq!(save.commit(), Err(fs::WRITE_MODE_FILE_NOT_CLOSED));
    let [first, second] = writers;
    drop(first);
    assert_eq!(save.commit(), Err(fs::WRITE_MODE_FILE_NOT_CLOSED));
    second.write(0, b"NEW", WriteOption::empty()).unwrap();
    drop(second);
    // A file that failed to open does not count.
    assert!(save.open_file(path("/no"), OpenMode::WRITE).is_err());
    save.commit().unwrap();
    drop(reader);
    assert_eq!(read_file(&save, name).unwrap(), b"NEW text");
}

#[test]
fn options_decide_which_copy_is_used() {
    initialize_pool();
    let tree = Arc::new(Tree::new());
    let base = FaultyFileSystem::new(tree.clone());
    let mut options = SaveDataOptions::default();

    // Without a journal there is only the working directory.
    let save = SaveData::new(base.clone(), options).unwrap();
    write_file(&save, path("/file"), b"1").unwrap();
    save.commit().unwrap();
    save.rollback().unwrap();
    assert_eq!(read_file(&*tree, path("/1/file")).unwrap(), b"1");
    assert_eq!(tree.entry_type(path("/0")), Err(fs::PATH_NOT_FOUND));
    let unsupported = fs::UNSUPPORTED_COMMIT_PROVISIONALLY_FOR_DIRECTORY_SAVE_DATA_FILE_SYSTEM;
    assert_eq!(save.commit_provisionally(1), Err(unsupported));
    assert_eq!(save.free_space_size(path("/file")), Ok(2));
    assert_eq!(save.total_space_size(path("/file")), Ok(0x1002));
    drop(save);

    // With support for it, but without using it, all changes go to the commit.
    options.is_journaling_supported = true;
    options.is_multi_commit_supported = true;
    let save = SaveData::new(base.clone(), options).unwrap();
    assert_eq!(read_file(&save, path("/file")).unwrap(), b"1");
    write_file(&save, path("/other"), b"2").unwrap();
    save.commit_provisionally(1).unwrap();
    save.commit().unwrap();
    assert_eq!(read_file(&*tree, path("/0/other")).unwrap(), b"2");
    assert_eq!(tree.entry_type(path("/1/other")), Err(fs::PATH_NOT_FOUND));

    save.create_directory(path("/a")).unwrap();
    save.rename_directory(path("/a"), path("/b")).unwrap();
    save.rename_file(path("/other"), path("/b/other")).unwrap();
    assert_eq!(
        save.delete_directory(path("/b")),
        Err(fs::DIRECTORY_NOT_EMPTY)
    );
    save.clean_directory_recursively(path("/b")).unwrap();
    save.delete_directory(path("/b")).unwrap();
    save.create_directory(path("/c")).unwrap();
    save.delete_directory_recursively(path("/c")).unwrap();
    let mode = OpenDirectoryMode::ALL;
    let directory = save.open_directory(Path::ROOT, mode).unwrap();
    assert_eq!(directory.entry_count(), Ok(1));
}
