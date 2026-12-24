// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

extern crate std;

use std::string::String;
use std::vec::Vec;
use std::{format, vec};

use ams_fs_mock::MockFileSystem;

use super::*;

const ID: ModuleId = {
    let mut id = [0; 0x20];
    id[0] = 0xAB;
    id[1] = 0x0C;
    id[2] = 0x12;
    ModuleId(id)
};

const FILE: &str = "/atmosphere/exefs_patches/example/AB0c12.ips";

/// Applies a file to 16 bytes with the value 0xFF that start at offset 4, of which 2 are protected.
fn patch(file: &[&[u8]]) -> Vec<u8> {
    let mut module = vec![0xFF; 16];
    let files = MockFileSystem::new();
    files.add(FILE, file.concat());
    let mut target = Target {
        module_id: ID,
        module: &mut module,
        offset: 4,
        protected_size: 6,
    };
    apply_patches(&files, "exefs_patches", &mut target);
    module
}

fn expected(changes: &[(usize, &[u8])]) -> Vec<u8> {
    let mut module = vec![0xFF; 16];
    for (offset, bytes) in changes {
        module[*offset..][..bytes.len()].copy_from_slice(bytes);
    }
    module
}

#[test]
fn applies_changes_of_both_formats() {
    let module = patch(&[
        b"PATCH",
        &[0, 0, 8, 0, 3, 1, 2, 3],
        &[0, 0, 12, 0, 0, 0, 2, 9],
        b"EOF",
    ]);
    assert_eq!(module, expected(&[(4, &[1, 2, 3]), (8, &[9, 9])]));

    let module = patch(&[
        b"IPS32",
        &[0, 0, 0, 8, 0, 3, 1, 2, 3],
        &[0, 0, 0, 12, 0, 0, 0, 2, 9],
        b"EEOF",
    ]);
    assert_eq!(module, expected(&[(4, &[1, 2, 3]), (8, &[9, 9])]));
}

#[test]
fn protects_the_header_and_stops_at_the_end() {
    let module = patch(&[
        b"PATCH",
        // Before, across and right at the end of the protected part.
        &[0, 0, 1, 0, 2, 1, 1],
        &[0, 0, 4, 0, 2, 1, 1],
        &[0, 0, 0, 0, 0, 0, 6, 1],
        &[0, 0, 5, 0, 3, 1, 2, 4],
        &[0, 0, 1, 0, 0, 0, 6, 3],
        b"EOF",
    ]);
    assert_eq!(module, expected(&[(2, &[3, 4])]));

    let module = patch(&[
        b"PATCH",
        &[0, 0, 18, 0, 4, 1, 2, 3, 4],
        &[0, 0, 20, 0, 1, 5],
        &[0, 0, 7, 0, 1, 6],
        &[0, 0, 17, 0, 0, 0xFF, 0xFF, 7],
        b"EOF",
    ]);
    assert_eq!(module, expected(&[(3, &[6]), (13, &[7, 7, 7])]));
}

#[test]
#[should_panic(expected = "after the end of the module")]
fn changes_after_the_end_panic() {
    patch(&[b"PATCH", &[0, 0, 21, 0, 1, 1], b"EOF"]);
}

#[test]
#[should_panic]
fn a_file_without_an_end_panics() {
    patch(&[b"PATCH", &[0, 0, 8, 0, 1, 1]]);
}

#[test]
fn large_changes_come_in_parts() {
    let content: Vec<u8> = (0..0x1234)
        .map(|index| index as u8 ^ (index >> 8) as u8)
        .collect();
    let files = MockFileSystem::new();
    files.add(
        FILE,
        [&b"IPS32"[..], &[0, 0, 0, 0, 0x12, 0x34], &content, b"EEOF"].concat(),
    );
    let mut module = vec![0; 0x2000];
    let mut target = Target {
        module_id: ID,
        module: &mut module,
        offset: 0,
        protected_size: 0x80,
    };
    apply_patches(&files, "exefs_patches", &mut target);
    assert!(module[..0x80].iter().all(|&byte| byte == 0));
    assert_eq!(module[0x80..0x1234], content[0x80..]);
    assert!(module[0x1234..].iter().all(|&byte| byte == 0));
}

#[test]
fn other_files_do_not_matter() {
    let change = [&b"PATCH"[..], &[0, 0, 0, 0, 1, 1], b"EOF"].concat();
    let full: String = ID.0.iter().map(|byte| format!("{byte:02x}")).collect();
    let applies = |path: &str, file: &[u8]| {
        let files = MockFileSystem::new();
        files.add(path, file);
        let mut module = [0];
        let mut target = Target {
            module_id: ID,
            module: &mut module,
            offset: 0,
            protected_size: 0,
        };
        apply_patches(&files, "nro_patches", &mut target);
        module == [1]
    };
    for name in [&full, "ab0c12", "AB0C1200"] {
        assert!(applies(
            &format!("/atmosphere/nro_patches/a/{name}.ips"),
            &change
        ));
    }
    for name in [
        "ab0c",
        "ab0c1",
        "ab0c13",
        "ab0c1201",
        "ab0c1g",
        "",
        &format!("{full}00"),
    ] {
        assert!(!applies(
            &format!("/atmosphere/nro_patches/a/{name}.ips"),
            &change
        ));
    }
    assert!(!applies("/atmosphere/nro_patches/a/ab0c12.txt", &change));
    assert!(!applies("/atmosphere/nro_patches/ab0c12.ips", &change));
    assert!(!applies("/atmosphere/nro_patches/a/b/ab0c12.ips", &change));
    assert!(!applies("/atmosphere/exefs_patches/a/ab0c12.ips", &change));
    assert!(!applies("/atmosphere/nro_patches/a/ab0c12.ips", b"PATCX"));
    assert!(!applies("/atmosphere/nro_patches/a/ab0c12.ips", b"PAT"));
}
