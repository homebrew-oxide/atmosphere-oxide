// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Opens the sections of archives that are built here.

#[path = "../../ams-fssystem/tests/common/mod.rs"]
mod common;

use ams_fs::{OpenMode, Path, ReadOption};
use ams_fssrv::{StorageOnNcaCreator, create_partition_file_system};
use ams_fssystem::NcaFsHeader;
use ams_results::fs;
use ams_svc_user::simulation;
use bytemuck::Zeroable;
use common::*;

#[test]
fn archives_have_partitions() {
    initialize_pool();
    simulation::run(|| {
        let content = Random(1).content(0x1_2345);
        let mut partition = b"PFS0\x01\0\0\0\x08\0\0\0\0\0\0\0".to_vec();
        partition.extend([0; 8]);
        partition.extend((content.len() as u64).to_le_bytes());
        partition.extend([0; 8]);
        partition.extend(b"content\0");
        partition.extend(&content);

        let mut archive = Archive::new();
        let mut header = NcaFsHeader::zeroed();
        let mut image = add_sha256(&mut header, &partition, 0x1000);
        encrypt_ctr(&mut header, &mut image, archive.next_offset());
        archive.add_section(header, &image);

        let creator = StorageOnNcaCreator::new(configuration(), buffer_manager());
        let reader = creator.create_nca_reader(shared(archive.build())).unwrap();
        let section = creator.create(reader.clone(), 0).unwrap();
        let file_system = create_partition_file_system(section.storage).unwrap();
        let file = file_system
            .open_file(Path::from_static("/content"), OpenMode::READ)
            .unwrap();
        let mut bytes = vec![0; content.len()];
        let size = file.read(0, &mut bytes, ReadOption::empty());
        assert_eq!(size, Ok(content.len()));
        assert_eq!(bytes, content);

        let missing = creator.create(reader, 1);
        assert_eq!(missing.err(), Some(fs::PARTITION_NOT_FOUND));
        let damaged = creator.create_nca_reader(shared(vec![0; 0xC00]));
        assert_eq!(damaged.err(), Some(fs::INVALID_NCA_SIGNATURE));
    });
}

#[test]
fn updates_have_parts_of_the_original() {
    initialize_pool();
    simulation::run(|| {
        let mut random = Random(2);
        let old_content = random.content(0x2_4567);
        let mut new_content = old_content.clone();
        new_content[0x9000..0xA000].fill(1);

        let mut original = Archive::new();
        let mut header = NcaFsHeader::zeroed();
        let mut old_image = add_integrity(&mut header, &old_content, 14);
        old_image.resize(align_up(old_image.len(), 0x200), 0);
        let mut encrypted = old_image.clone();
        encrypt_ctr(&mut header, &mut encrypted, original.next_offset());
        original.add_section(header, &encrypted);

        let mut update = Archive::new();
        let mut header = NcaFsHeader::zeroed();
        let mut new_image = add_integrity(&mut header, &new_content, 14);
        new_image.resize(align_up(new_image.len(), 0x200), 0);
        let offset = update.next_offset();
        let image = add_patch(&mut header, &old_image, &new_image, offset, false);
        update.add_section(header, &image);

        let creator = StorageOnNcaCreator::new(configuration(), buffer_manager());
        let [original, update] = [original, update]
            .map(|archive| creator.create_nca_reader(shared(archive.build())).unwrap());
        let section = creator.create_with_patch(original, update, 0).unwrap();
        let mut bytes = vec![0; new_content.len()];
        section.storage.read(0, &mut bytes).unwrap();
        assert!(bytes == new_content);
    });
}
