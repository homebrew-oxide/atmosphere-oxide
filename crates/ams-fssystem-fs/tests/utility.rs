// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod common;

use std::sync::Arc;

use ams_fs::*;
use ams_fssystem_fs::*;
use ams_results::{Result, fs};
use common::{FaultyFileSystem, Tree, contents, path, read_file, write_file};

fn tree() -> Arc<Tree> {
    let tree = Arc::new(Tree::new());
    for name in ["/a", "/a/b", "/a/b/c", "/a/empty", "/ab"] {
        tree.create_directory(path(name)).unwrap();
    }
    write_file(&tree, path("/a/1"), &[1; 0x25]).unwrap();
    write_file(&tree, path("/a/b/2"), b"").unwrap();
    write_file(&tree, path("/a/b/c/3"), &[3; 0x10]).unwrap();
    tree
}

#[test]
fn directories_are_visited_in_order() {
    let tree = tree();
    let mut visits = Vec::new();
    iterate_directory_recursively(&tree, path("/a"), |visit, path| {
        let kind = match visit {
            Visit::EnterDirectory(entry) => {
                assert!(path.as_bytes().ends_with(entry.name()));
                "enter"
            }
            Visit::ExitDirectory => "exit",
            Visit::File(_) => "file",
        };
        visits.push(format!(
            "{kind} {}",
            str::from_utf8(path.as_bytes()).unwrap()
        ));
        Ok(())
    })
    .unwrap();
    let expected = [
        "file /a/1",
        "enter /a/b",
        "file /a/b/2",
        "enter /a/b/c",
        "file /a/b/c/3",
        "exit /a/b/c",
        "exit /a/b",
        "enter /a/empty",
        "exit /a/empty",
    ];
    assert_eq!(visits, expected);

    let mut count = 0;
    let result = iterate_directory_recursively(&tree, Path::ROOT, |_, _| {
        count += 1;
        match count {
            3 => Err(fs::NOT_IMPLEMENTED),
            _ => Ok(()),
        }
    });
    assert_eq!((result, count), (Err(fs::NOT_IMPLEMENTED), 3));
    let missing = iterate_directory_recursively(&tree, path("/no"), |_, _| Ok(()));
    assert_eq!(missing, Err(fs::PATH_NOT_FOUND));
}

#[test]
fn directories_are_copied_with_small_buffers() {
    let source = tree();
    let expected = contents(&source, path("/a")).unwrap();
    for buffer_size in [1, 0x10, 0x100] {
        let target = Tree::new();
        target.create_directory(path("/copy")).unwrap();
        let mut buffer = vec![0; buffer_size];
        let copy = |buffer: &mut [u8]| {
            copy_directory_recursively(&target, &source, path("/copy"), path("/a"), buffer)
        };
        copy(&mut buffer).unwrap();
        assert_eq!(contents(&target, path("/copy")).unwrap(), expected);
        assert_eq!(copy(&mut buffer), Err(fs::PATH_ALREADY_EXISTS));
    }

    // Every error ends the copy.
    let faulty = FaultyFileSystem::new(source);
    faulty.fail(0, 0, fs::NOT_IMPLEMENTED);
    let copy = |faulty: &FaultyFileSystem| {
        let target = Tree::new();
        copy_directory_recursively(&target, faulty, Path::ROOT, path("/a"), &mut [0; 0x10])
    };
    copy(&faulty).unwrap();
    for step in 0..faulty.operation_count() {
        faulty.fail(step, 1, fs::DATA_CORRUPTED.into());
        assert_eq!(copy(&faulty), Err(fs::DATA_CORRUPTED.into()));
    }
}

#[test]
fn directories_are_created_with_their_parents() {
    let tree = tree();
    ensure_directory(&tree, path("/a/x/y/z")).unwrap();
    assert_eq!(has_directory(&tree, path("/a/x/y/z")), Ok(true));
    ensure_directory(&tree, path("/a/x/y/z")).unwrap();
    ensure_directory(&tree, Path::ROOT).unwrap();
    assert_eq!(
        ensure_directory(&tree, path("/a/1/y")),
        Err(fs::PATH_ALREADY_EXISTS)
    );
    ensure_directory(&tree, path("/a/1")).unwrap();

    assert_eq!(has_file(&tree, path("/a/1")), Ok(true));
    assert_eq!(has_directory(&tree, path("/a/1")), Ok(false));
    assert_eq!(has_file(&tree, path("/a")), Ok(false));
    assert_eq!(has_file(&tree, path("/no")), Ok(false));
    let faulty = FaultyFileSystem::new(tree);
    faulty.fail(0, 1, fs::DATA_CORRUPTED.into());
    assert_eq!(
        has_file(&faulty, path("/a")),
        Err(fs::DATA_CORRUPTED.into())
    );
}

#[test]
fn only_so_many_things_are_open() {
    let limit = Arc::new(OpenCountLimit::new(3));
    let pinned = Arc::new(());
    let two = limit.acquire(2, pinned.clone()).unwrap();
    let failed = limit.acquire(2, pinned.clone());
    assert_eq!(failed.err(), Some(fs::OPEN_COUNT_LIMIT));
    let one = limit.acquire(1, pinned.clone()).unwrap();
    assert!(limit.acquire(1, ()).is_err());
    assert_eq!(Arc::strong_count(&pinned), 3);
    assert!(Arc::ptr_eq(two.pinned(), one.pinned()));
    drop(two);
    drop(one);
    assert_eq!(Arc::strong_count(&pinned), 1);
    limit.acquire(3, ()).unwrap();
    limit.acquire(3, ()).unwrap();
}

/// Uses every operation with a path. The files are those of [`tree`] in `/a`.
fn use_all<F: FileSystem>(file_system: &F, tree: &Tree) -> Result {
    file_system.create_directory(path("/b/new"))?;
    file_system.rename_directory(path("/b/new"), path("/b/old"))?;
    write_file(file_system, path("/b/old/file"), b"text")?;
    file_system.rename_file(path("/b/old/file"), path("/b/old/text"))?;
    assert_eq!(read_file(file_system, path("/b/old/text"))?, b"text");
    assert_eq!(read_file(tree, path("/a/b/old/text"))?, b"text");
    let directory = file_system.open_directory(path("/b/old"), OpenDirectoryMode::ALL)?;
    assert_eq!(directory.entry_count()?, 1);
    file_system.delete_file(path("/b/old/text"))?;
    file_system.delete_directory(path("/b/old"))?;
    let entry_type = file_system.entry_type(path("/b/old"));
    assert_eq!(entry_type, Err(fs::PATH_NOT_FOUND));
    file_system.clean_directory_recursively(path("/b"))?;
    assert!(!has_directory(tree, path("/a/b/c"))?);
    file_system.delete_directory_recursively(path("/b"))?;
    assert!(!has_directory(tree, path("/a/b"))?);

    // The tree returns the length of the path here.
    assert_eq!(file_system.free_space_size(path("/xyz"))?, 6);
    assert_eq!(file_system.total_space_size(path("/xyz"))?, 0x1006);
    assert!(file_system.file_time_stamp(path("/xyz"))?.is_local_time());
    let mut output = [0];
    file_system.query_entry(&mut output, &[1], QueryId(2), path("/xyz"))?;
    assert_eq!(output, [1 + 2 + 6]);
    file_system.commit()?;
    assert_eq!(
        file_system.commit_provisionally(0),
        Err(fs::NOT_IMPLEMENTED)
    );
    assert_eq!(file_system.rollback(), Err(fs::NOT_IMPLEMENTED));
    assert_eq!(file_system.flush(), Err(fs::NOT_IMPLEMENTED));
    Ok(())
}

#[test]
fn a_directory_can_be_the_root() {
    let tree = tree();
    let file_system = SubDirectoryFileSystem::new(tree.clone(), path("/a")).unwrap();
    assert_eq!(
        contents(&file_system, Path::ROOT),
        contents(&tree, path("/a"))
    );
    use_all(&file_system, &tree).unwrap();
}

#[test]
fn a_directory_can_be_somewhere_else() {
    let tree = tree();
    let redirect = |before, after| {
        DirectoryRedirectionFileSystem::new(tree.clone(), path(before), path(after)).unwrap()
    };
    let file_system = redirect("/x", "/a");
    assert_eq!(
        contents(&file_system, path("/x")),
        contents(&tree, path("/a"))
    );
    assert_eq!(contents(&file_system, path("/ab")), Ok(vec![]));
    // Only the text decides. "/xb" has "b" behind "/x".
    assert_eq!(has_directory(&file_system, path("/xb")), Ok(true));
    let sub = SubDirectoryFileSystem::new(file_system, path("/x")).unwrap();
    use_all(&sub, &tree).unwrap();
}
