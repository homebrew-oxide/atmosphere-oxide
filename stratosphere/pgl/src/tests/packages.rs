// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::vec::Vec;

use ams_fs::ContentAttributes;
use ams_fs_mock::MockFileSystem;
use ams_ncm::ContentInfo;
use ams_ncm::meta::{Digest, PackagedContentInfo, PackagedContentMetaHeader};
use ams_ncm_types::{ContentId, ContentMetaType, ContentType};
use ams_pgl::ProgramLaunchProperty;
use ams_results::{Error, fs, ncm, pgl};
use ams_svc_user::simulation;

use super::console::*;

const ID: u64 = 0x0100_AAAA_BBBB_C000;

pub fn content_meta(contents: &[(ContentType, u8)]) -> Vec<u8> {
    let header = PackagedContentMetaHeader {
        id: ID,
        version: 0x3_0000,
        content_type: ContentMetaType::APPLICATION,
        content_count: contents.len() as u16,
        ..bytemuck::Zeroable::zeroed()
    };
    let mut bytes = bytemuck::bytes_of(&header).to_vec();
    for &(content_type, id_offset) in contents {
        let id = ContentId([0xA0 + id_offset; 0x10]);
        let info = ContentInfo::new(id, 1, ContentAttributes::empty(), content_type, id_offset);
        let digest = Digest([0; 0x20]);
        bytes.extend_from_slice(bytemuck::bytes_of(&PackagedContentInfo { digest, info }));
    }
    bytes
}

pub fn add_package(console: &Console) {
    let package = MockFileSystem::new();
    package.add("/00.cnmt.xml", b"");
    package.add("/0f.CNMT.nca", b"");
    package.add("/a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1.nca", b"");
    package.add("/a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2.nca", b"");
    let meta = content_meta(&[
        (ContentType::CONTROL, 0),
        (ContentType::PROGRAM, 2),
        (ContentType::PROGRAM, 1),
    ]);
    let mut state = console.0.lock();
    state.packages.insert(b"@Host:/a.nsp".to_vec(), package);
    let path = b"@Host:/a.nsp/0f.CNMT.nca".to_vec();
    state.content_metas.insert(path, meta);
}

fn property(id_offset: u8) -> ProgramLaunchProperty {
    let mut property = ProgramLaunchProperty::new(ID, 0x3_0000, ContentType::PROGRAM, id_offset);
    property.content_meta_type = ContentMetaType::APPLICATION;
    property
}

#[test]
fn starts_the_first_program_of_a_file() {
    simulation::run(|| {
        let launcher = new_launcher(add_package);
        let path = b"@Host:/a.nsp\0rest";
        assert_eq!(launcher.host_program_launch_property(path), Ok(property(1)));
        assert_eq!(launcher.launch_program_from_host(path, 1), Ok(1));
        launcher.expect_calls(&[
            "open resolver",
            "redirect 100aaaabbbbc000 @Host:/a.nsp/a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1.nca",
            "launch 100aaaabbbbc000 1 1",
        ]);
        assert!(launcher.is_running_process(1));
    });
}

#[test]
fn starts_the_program_of_a_directory() {
    simulation::run(|| {
        let launcher = new_launcher(|console| {
            let package = MockFileSystem::new();
            package.add("/meta0.ncd/file", b"");
            package.add("/program0.ncd/file", b"");
            let mut state = console.0.lock();
            for path in ["C:/a.nspd", "C:/a.nspd/"] {
                state.packages.insert(path.into(), package.clone());
                let path = std::format!("{path}/meta0.ncd/");
                state.content_metas.insert(path.into(), content_meta(&[]));
            }
        });
        for (path, redirected) in [
            ("C:/a.nspd", "C:/a.nspd/program0.ncd/"),
            ("C:/a.nspd/PROGRAM0.ncd/", "C:/a.nspd//program0.ncd/"),
        ] {
            let result = launcher.host_program_launch_property(path.as_bytes());
            assert_eq!(result, Ok(property(0)));
            launcher
                .launch_program_from_host(path.as_bytes(), 0)
                .unwrap();
            launcher.expect_calls(&[
                "open resolver",
                &std::format!("redirect 100aaaabbbbc000 {redirected}"),
                "launch 100aaaabbbbc000 1 0",
            ]);
        }
    });
}

#[test]
fn damaged_packages_do_not_start() {
    simulation::run(|| {
        let launcher = new_launcher(add_package);
        let console = launcher.system();
        let start = |path: &[u8]| launcher.launch_program_from_host(path, 0);
        let expect = |error: Error| assert_eq!(start(b"@Host:/a.nsp"), Err(error));

        assert_eq!(start(b"@Host:/a.xci"), Err(fs::PATH_NOT_FOUND));
        assert_eq!(start(b""), Err(fs::PATH_NOT_FOUND));
        assert_eq!(start(b"@Host:/b.nsp"), Err(fs::TARGET_NOT_FOUND));
        assert_eq!(start(&[b'a'; 0x300]), Err(pgl::BUFFER_NOT_ENOUGH));
        let mut path = [b'a'; 0x2FF];
        path[0x2FB..].copy_from_slice(b".nsp");
        assert_eq!(start(&path), Err(fs::TARGET_NOT_FOUND));
        let package = console.0.lock().packages[&b"@Host:/a.nsp"[..]].clone();
        console
            .0
            .lock()
            .packages
            .insert(path.to_vec(), package.clone());
        assert_eq!(start(&path), Err(pgl::BUFFER_NOT_ENOUGH));

        let set_meta = |meta: Vec<u8>| {
            let path = b"@Host:/a.nsp/0f.CNMT.nca".to_vec();
            console.0.lock().content_metas.insert(path, meta);
        };
        set_meta(content_meta(&[(ContentType::PROGRAM, 3)]));
        expect(pgl::APPLICATION_CONTENT_NOT_FOUND);
        console.take_calls();
        set_meta(content_meta(&[(ContentType::CONTROL, 0)]));
        expect(pgl::APPLICATION_CONTENT_NOT_FOUND);
        let mut meta = content_meta(&[(ContentType::PROGRAM, 1)]);
        meta.pop();
        set_meta(meta);
        expect(ncm::INVALID_CONTENT_META_FILE_SIZE);
        console.0.lock().content_metas.clear();
        expect(fs::TARGET_NOT_FOUND);
        package.set_failure(Some(fs::TARGET_LOCKED));
        expect(fs::TARGET_LOCKED);
        launcher.expect_calls(&[]);
    });
}

#[test]
fn packages_need_a_content_meta() {
    simulation::run(|| {
        let launcher = new_launcher(|console| {
            let package = MockFileSystem::new();
            package.add("/a.cnmt.nca/file", b"");
            let mut state = console.0.lock();
            state.packages.insert(b"a.nsp".to_vec(), package);
        });
        let result = launcher.launch_program_from_host(b"a.nsp", 0);
        assert_eq!(result, Err(pgl::CONTENT_META_NOT_FOUND));
    });
}
