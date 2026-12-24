// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Opens archives with content metas, and archives that are something else.

mod common;

use std::sync::Arc;

use ams_fs::rom::{HierarchicalRomFileTable, RomFileInfo, RomFileSystemInformation};
use ams_fs::{ContentAttributes, FileSystem, MemoryStorage, OpenMode, ReadOption, Storage};
use ams_fssystem::{NcaContentType, NcaDistributionType, NcaFsHeader, NcaFsType};
use ams_ncm::{Path, Platform};
use ams_results::{Error, Result, fs};
use ams_settings::PlatformRegion;
use ams_svc_user::simulation;
use ams_sysupdater::ContentMetas;
use bytemuck::Zeroable;
use common::archive::{add_integrity, encrypt_ctr};
use common::{TestConsole, archive_of, creator, meta_archive, partition_image};

const DATA: &[u8] = b"a content meta";
const FILE: &str = "/SystemContent.cnmt";

fn open(console: &Arc<TestConsole>, path: &str) -> Result<Arc<dyn FileSystem>> {
    let platform = ContentMetas::new(console.clone(), creator());
    assert!(!platform.is_development());
    let path = Path::new(path.as_bytes()).unwrap();
    platform.open_content_meta(&path, ContentAttributes::empty())
}

fn error(console: &Arc<TestConsole>, path: &str) -> Option<Error> {
    open(console, path).err()
}

fn assert_content(file_system: &dyn FileSystem) {
    let path = ams_fs::Path::from_static(FILE);
    let file = file_system.open_file(path, OpenMode::READ).unwrap();
    let mut data = [0; 0x20];
    let size = file.read(0, &mut data, ReadOption::empty()).unwrap();
    assert_eq!(&data[..size], DATA);
}

fn console() -> Arc<TestConsole> {
    Arc::new(TestConsole::new(PlatformRegion::GLOBAL))
}

#[test]
fn archives_are_on_the_sd_card_or_in_the_system() {
    simulation::run(|| {
        let console = console();
        let archive = meta_archive(DATA);
        console.sd_card.write("/a/one.cnmt.nca", &archive);
        console.sd_card.write("/a/TWO.NCA", &archive);
        console.sd_card.write("/a.nsp/x.nca", &archive);
        console
            .system_contents()
            .write("/registered/x.nca", &archive);

        for path in [
            "@Sdcard:/a/one.cnmt.nca",
            "@Sdcard://a/./b/../one.cnmt.nca",
            "@Sdcard:/a/TWO.NCA",
            "@Sdcard:/a.nsp/x.nca",
            "@SystemContent://registered/x.nca",
        ] {
            assert_content(&open(&console, path).unwrap());
        }

        for path in [
            "@Sdcard:/a/one.cnmt",
            "@Sdcard:/a/one.nca.txt",
            "@Sdcard:/a/three.nca",
            "@SystemContent0:/registered/x.nca",
            "@SdCardContent:/a/one.cnmt.nca",
            "@User:/a/one.cnmt.nca",
            "/a/one.cnmt.nca",
        ] {
            assert_eq!(error(&console, path), Some(fs::PATH_NOT_FOUND), "{path}");
        }

        let result = error(&console, "@Sdcard:");
        assert_eq!(result, Some(fs::INVALID_PATH_FORMAT));

        *console.sd_card_error.lock().unwrap() = Some(fs::SD_CARD_NOT_PRESENT);
        let result = error(&console, "@Sdcard:/a/one.txt");
        assert_eq!(result, Some(fs::SD_CARD_NOT_PRESENT));
    });
}

#[test]
fn archives_can_be_in_a_package() {
    simulation::run(|| {
        let console = console();
        let package = partition_image("inner.cnmt.nca", &meta_archive(DATA));
        console.sd_card.write("/a/update.nsp", &package);
        console.sd_card.write("/a/x.nspx.NSP", &package);
        for path in [
            "@Sdcard:/a/update.nsp/inner.cnmt.nca",
            "@Sdcard:/a/x.nspx.NSP/inner.cnmt.nca",
        ] {
            assert_content(&open(&console, path).unwrap());
        }
        let result = error(&console, "@Sdcard:/a/update.nsp/other.cnmt.nca");
        assert_eq!(result, Some(fs::PATH_NOT_FOUND));
        // The package itself is no archive.
        assert!(open(&console, "@Sdcard:/a/update.nsp").is_err());
    });
}

/// Returns a RomFS image with the file.
fn rom_fs_image() -> Vec<u8> {
    const HEADER_SIZE: i64 = 0x200;
    let sizes = [0xC, 0x40, 0xC, 0x80];
    let storages = sizes.map(|size| Arc::new(MemoryStorage::new(vec![0; size])));
    let [directory_buckets, directories, file_buckets, files] = storages.clone();
    HierarchicalRomFileTable::format(&directory_buckets, &file_buckets).unwrap();
    let mut table =
        HierarchicalRomFileTable::new(directory_buckets, directories, file_buckets, files).unwrap();
    table.create_root_directory().unwrap();
    let info = RomFileInfo {
        offset: 0,
        size: DATA.len() as i64,
    };
    table.create_file(FILE.as_bytes(), info).unwrap();
    drop(table);

    let mut offset = HEADER_SIZE + 0x20;
    let [directory_buckets, directories, file_buckets, files] = sizes.map(|size| {
        offset += size as i64;
        offset - size as i64
    });
    let information = RomFileSystemInformation {
        size: size_of::<RomFileSystemInformation>() as i64,
        directory_bucket_offset: directory_buckets,
        directory_bucket_size: sizes[0] as i64,
        directory_entry_offset: directories,
        directory_entry_size: sizes[1] as i64,
        file_bucket_offset: file_buckets,
        file_bucket_size: sizes[2] as i64,
        file_entry_offset: files,
        file_entry_size: sizes[3] as i64,
        body_offset: HEADER_SIZE,
    };
    let mut image = bytemuck::bytes_of(&information).to_vec();
    image.resize(HEADER_SIZE as usize, 0);
    image.extend(DATA);
    image.resize(HEADER_SIZE as usize + 0x20, 0);
    for (storage, size) in storages.iter().zip(sizes) {
        let mut table = vec![0; size];
        storage.read(0, &mut table).unwrap();
        image.extend(table);
    }
    image
}

#[test]
fn only_archives_with_content_metas_open() {
    simulation::run(|| {
        let console = console();
        let check = |archive: &common::archive::Archive| {
            console.sd_card.write("/x.nca", &archive.build());
            open(&console, "@Sdcard:/x.nca")
        };
        let image = partition_image(&FILE[1..], DATA);
        let archive = archive_of(NcaContentType::META, &image);
        assert_content(&check(&archive).unwrap());

        let program = archive_of(NcaContentType::PROGRAM, &image);
        let error = check(&program).err();
        assert_eq!(error, Some(fs::PRECONDITION_VIOLATION.error()));
        let mut game_card = archive.clone();
        game_card.header.distribution_type = NcaDistributionType::GAME_CARD;
        let error = check(&game_card).err();
        assert_eq!(error, Some(fs::PERMISSION_DENIED.error()));
        let mut unknown = archive.clone();
        unknown.fs_headers[0].fs_type = NcaFsType(7);
        let error = check(&unknown).err();
        assert_eq!(error, Some(fs::INVALID_NCA_FILE_SYSTEM_TYPE));

        let mut signed = archive.build();
        // The signature is outside of the encryption.
        signed[0] ^= 1;
        console.sd_card.write("/x.nca", &signed);
        let error = open(&console, "@Sdcard:/x.nca").err();
        assert_eq!(error, Some(fs::NCA_HEADER_SIGNATURE1_VERIFICATION_FAILED));

        let mut rom_fs = common::archive::Archive::new();
        rom_fs.header.content_type = NcaContentType::META;
        let mut header = NcaFsHeader::zeroed();
        let mut section = add_integrity(&mut header, &rom_fs_image(), 14);
        encrypt_ctr(&mut header, &mut section, rom_fs.next_offset());
        rom_fs.add_section(header, &section);
        assert_content(&check(&rom_fs).unwrap());
    });
}
