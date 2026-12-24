// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Archives with all kinds of sections.

use std::sync::Arc;

use ams_fs::{AesCtrKeyTypes, SpeedEmulationMode};
use ams_fssystem::*;
use ams_fssystem_mock::*;
use ams_results::fs;
use ams_svc_user::simulation;
use bytemuck::Zeroable;

fn run(test: impl FnOnce()) {
    initialize_pool();
    simulation::run(test);
}

#[test]
fn sections() {
    run(|| {
        let mut random = Random(1);
        let contents: Vec<_> = [0x1_5678, 0x9345, 0x3_0001, 0x1_4000]
            .map(|size| random.content(size))
            .into();
        let mut archive = Archive::new();

        let mut header = NcaFsHeader::zeroed();
        let image = add_sha256(&mut header, &contents[0], 0x1000);
        header.encryption_type = NcaEncryptionType::NONE;
        archive.add_section(header, &image);

        let mut header = NcaFsHeader::zeroed();
        let mut image = add_integrity(&mut header, &contents[1], 14);
        image.resize(align_up(image.len(), 0x200), 0);
        header.encryption_type = NcaEncryptionType::AES_XTS;
        encrypt_xts(&mut image, &[[0; 16]; 2], archive.next_offset());
        archive.add_section(header, &image);

        let mut header = NcaFsHeader::zeroed();
        let compressed = add_compression(&mut header, &contents[2], &mut random);
        let mut image = add_integrity(&mut header, &compressed, 14);
        encrypt_ctr(&mut header, &mut image, archive.next_offset());
        archive.add_section(header, &image);

        let mut header = NcaFsHeader::zeroed();
        let mut image = add_integrity(&mut header, &contents[3], 14);
        let hashes_size = header.hash_target_offset().unwrap() as usize;
        let offset = archive.next_offset() + hashes_size;
        encrypt_ctr(&mut header, &mut image[hashes_size..], offset);
        header.encryption_type = NcaEncryptionType::AES_CTR_SKIP_LAYER_HASH;
        archive.add_section(header, &image);

        let reader = open(archive.build()).unwrap();
        assert_eq!(reader.fs_count(), 4);
        assert_eq!(reader.key_generation(), KEY_GENERATION);
        assert_eq!(*reader.decryption_key(NcaDecryptionKey::AesCtr), BODY_KEY);
        let driver = driver(reader);
        for (index, content) in contents.iter().enumerate() {
            let opened = driver.open_storage(index).unwrap();
            check_content(&*opened.storage, content, &mut random);
        }
        assert_eq!(driver.open_storage(4).unwrap_err(), fs::PARTITION_NOT_FOUND);
    });
}

/// Changes some ranges, so that a patch has old and new data.
fn change(content: &[u8], random: &mut Random) -> Vec<u8> {
    let mut content = content.to_vec();
    for _ in 0..6 {
        let size = 1 + random.below(0x3000);
        let offset = random.below(content.len() - size);
        content[offset..offset + size].copy_from_slice(&random.bytes(size));
    }
    content.extend(random.bytes(0x1234));
    content
}

#[test]
fn updates() {
    run(|| {
        let mut random = Random(2);
        for has_meta_hashes in [false, true] {
            let old_content = random.content(0x1_0567);
            let new_content = change(&old_content, &mut random);

            let mut original = Archive::new();
            let mut header = NcaFsHeader::zeroed();
            let mut old_image = add_integrity(&mut header, &old_content, 14);
            old_image.resize(align_up(old_image.len(), 0x200), 0);
            let mut encrypted = old_image.clone();
            encrypt_ctr(&mut header, &mut encrypted, original.next_offset());
            original.add_section(header, &encrypted);

            let mut update = Archive::new();
            // The archives have different offsets.
            update.add_section(NcaFsHeader::zeroed(), &[1; 0x600]);
            let mut header = NcaFsHeader::zeroed();
            let mut new_image = add_integrity(&mut header, &new_content, 14);
            new_image.resize(align_up(new_image.len(), 0x200), 0);
            let offset = update.next_offset();
            let image = add_patch(&mut header, &old_image, &new_image, offset, has_meta_hashes);
            update.add_section(header, &image);
            // The section has the same index in both.
            update.header.fs_info.swap(0, 1);
            update.fs_headers.swap(0, 1);

            let mut context = NcaStorageContext::default();
            let driver = NcaFileSystemDriver::with_original(
                Arc::new(open(original.build()).unwrap()),
                Arc::new(open(update.build()).unwrap()),
                buffer_manager(),
            );
            let opened = driver.open_storage_with_context(0, &mut context).unwrap();
            check_content(&*opened.storage, &new_content, &mut random);
            assert_eq!(context.patch_layer_info_storage.is_some(), has_meta_hashes);
            check_content(&context.indirect_storage.unwrap(), &new_image, &mut random);
            let info = opened.storage.query_range(0, 1).unwrap();
            assert_eq!(
                info.aes_ctr_key_types,
                AesCtrKeyTypes::INTERNAL_KEY_FOR_HARDWARE_AES
            );

            // The original can also come from the caller.
            let mut context = NcaStorageContext {
                open_raw_storage: true,
                external_original_storage: Some(shared(old_image)),
                ..NcaStorageContext::default()
            };
            let driver = ams_fssystem_mock::driver(open(update.build()).unwrap());
            let opened = driver.open_storage_with_context(0, &mut context).unwrap();
            check_content(&*opened.storage, &new_image, &mut random);

            // Without the original, only new data is there.
            let mut context = NcaStorageContext::default();
            let error = driver.open_storage_with_context(0, &mut context);
            let error = error.and_then(|opened| {
                let mut buffer = vec![0; new_content.len()];
                opened.storage.read(0, &mut buffer)
            });
            assert!(fs::INDIRECT_STORAGE_CORRUPTED.contains(error.unwrap_err()));
        }
    });
}

#[test]
fn holes() {
    run(|| {
        let mut random = Random(3);
        for has_meta_hashes in [false, true] {
            let content = random.bytes(0x1_8000);
            let holes = [0x4400..0x6000, 0x6200..0xA000, 0x1_0000..0x1_8000];
            let mut archive = Archive::new();
            archive.add_section(NcaFsHeader::zeroed(), &[1; 0x1000]);
            let physical_offset = archive.next_offset();

            // The section begins where it was before it had holes.
            let fs_offset = 0x10_0000;
            let mut header = NcaFsHeader::zeroed();
            let mut image = content.clone();
            encrypt_ctr(&mut header, &mut image, fs_offset);
            let data = add_holes(
                &mut header,
                &image,
                &holes,
                physical_offset,
                has_meta_hashes,
            );
            archive.file.extend(data);
            archive.add_range(header, fs_offset, fs_offset + image.len());

            let mut expected = image;
            for hole in holes {
                expected[hole].fill(0);
            }
            let driver = driver(open(archive.build()).unwrap());
            let mut context = NcaStorageContext::default();
            let opened = driver.open_storage_with_context(1, &mut context).unwrap();
            assert_eq!(context.sparse_layer_info_storage.is_some(), has_meta_hashes);
            let sparse_storage = context.current_sparse_storage.unwrap();
            check_content(&sparse_storage, &expected, &mut random);
            crypt_ctr(&mut expected, &BODY_KEY, UPPER_IV, fs_offset);
            check_content(&*opened.storage, &expected, &mut random);
            assert_eq!(expected[..0x4400], content[..0x4400]);

            // Without entries everything is a hole.
            let bucket = &mut archive.fs_headers[1].sparse_info.bucket;
            bucket.header = BucketTreeHeader::new(0);
            let driver = ams_fssystem_mock::driver(open(archive.build()).unwrap());
            let mut context = NcaStorageContext::default();
            driver.open_storage_with_context(1, &mut context).unwrap();
            let sparse_storage = context.current_sparse_storage.unwrap();
            check_content(&sparse_storage, &vec![0; content.len()], &mut random);
        }
    });
}

/// An update whose original has holes where the update has new data.
#[test]
fn holes_in_the_original() {
    run(|| {
        let mut random = Random(4);
        let old_content = random.content(0x3_0000);
        let mut new_content = old_content.clone();
        new_content[0x1_0000..0x1_8000].copy_from_slice(&random.bytes(0x8000));

        let mut original = Archive::new();
        original.add_section(NcaFsHeader::zeroed(), &[1; 0x200]);
        let fs_offset = 0x8_0000;
        let physical_offset = original.next_offset();
        let mut header = NcaFsHeader::zeroed();
        let old_image = add_integrity(&mut header, &old_content, 14);
        let data_offset = header.hash_target_offset().unwrap() as usize;
        let mut encrypted = old_image.clone();
        encrypt_ctr(&mut header, &mut encrypted, fs_offset);
        let hole = data_offset + 0x1_0000..data_offset + 0x1_8000;
        let data = add_holes(&mut header, &encrypted, &[hole], physical_offset, true);
        original.file.extend(data);
        original.add_range(header, fs_offset, fs_offset + encrypted.len());
        original.header.fs_info.swap(0, 1);
        original.fs_headers.swap(0, 1);

        let mut update = Archive::new();
        let mut header = NcaFsHeader::zeroed();
        let new_image = add_integrity(&mut header, &new_content, 14);
        let offset = update.next_offset();
        let image = add_patch(&mut header, &old_image, &new_image, offset, true);
        update.add_section(header, &image);

        let driver = NcaFileSystemDriver::with_original(
            Arc::new(open(original.build()).unwrap()),
            Arc::new(open(update.build()).unwrap()),
            buffer_manager(),
        );
        let mut context = NcaStorageContext::default();
        let opened = driver.open_storage_with_context(0, &mut context).unwrap();
        check_content(&*opened.storage, &new_content, &mut random);
        assert!(context.original_sparse_storage.is_some());
        assert!(context.current_sparse_storage.is_none());
    });
}

#[test]
fn keys() {
    run(|| {
        let mut random = Random(5);
        let content = random.bytes(0x5000);
        let mut archive = Archive::new();
        let mut header = NcaFsHeader::zeroed();
        let mut image = add_sha256(&mut header, &content, 0x1000);
        encrypt_ctr(&mut header, &mut image, archive.next_offset());
        archive.add_section(header, &image);
        let key_types = |storage: &SharedStorage| {
            let info = storage.query_range(0, 0x1000).unwrap();
            info.aes_ctr_key_types
        };

        let opened = driver(open(archive.build()).unwrap()).open_storage(0);
        let storage = opened.unwrap().storage;
        check_content(&*storage, &content, &mut random);
        let hardware = AesCtrKeyTypes::INTERNAL_KEY_FOR_HARDWARE_AES;
        let software = AesCtrKeyTypes::INTERNAL_KEY_FOR_SOFTWARE_AES;
        for (mode, key_type) in [
            (SpeedEmulationMode::SLOWER, hardware),
            (SpeedEmulationMode::FASTER, software),
            (SpeedEmulationMode::NONE, hardware),
        ] {
            set_speed_emulation_mode(mode);
            assert_eq!(key_types(&storage), key_type);
        }

        let mut reader = open(archive.build()).unwrap();
        assert!(reader.has_valid_internal_key());
        assert!(reader.has_internal_decryption_key_for_aes_hw());
        reader.prioritize_software_aes();
        let storage = driver(reader).open_storage(0).unwrap().storage;
        check_content(&*storage, &content, &mut random);
        assert_eq!(key_types(&storage), software);

        let access_key = archive.use_external_key();
        let mut reader = open(archive.build()).unwrap();
        assert!(!reader.has_valid_internal_key());
        assert_eq!(reader.external_decryption_key(), None);
        reader.set_external_decryption_key(&access_key);
        assert_eq!(reader.external_decryption_key(), Some(&access_key));
        let storage = driver(reader).open_storage(0).unwrap().storage;
        check_content(&*storage, &content, &mut random);
        assert_eq!(
            key_types(&storage),
            AesCtrKeyTypes::EXTERNAL_KEY_FOR_HARDWARE_AES
        );

        // Without the ticket the key is wrong, which the hashes find out.
        let opened = driver(open(archive.build()).unwrap()).open_storage(0);
        assert_eq!(
            opened.unwrap_err(),
            fs::HIERARCHICAL_SHA256_HASH_VERIFICATION_FAILED
        );
    });
}

#[test]
fn damaged_headers() {
    run(|| {
        let mut archive = Archive::new();
        let mut header = NcaFsHeader::zeroed();
        header.encryption_type = NcaEncryptionType::NONE;
        let image = add_sha256(&mut header, &[1; 0x1000], 0x1000);
        archive.add_section(header, &image);
        let error = |change: &dyn Fn(&mut NcaHeader)| {
            let mut archive = archive.clone();
            change(&mut archive.header);
            open(archive.build()).unwrap_err()
        };
        for magic in [NcaHeader::MAGIC_0, NcaHeader::MAGIC_1, NcaHeader::MAGIC_2] {
            assert_eq!(
                error(&|header| header.magic = magic),
                fs::UNSUPPORTED_SDK_VERSION
            );
        }
        assert_eq!(error(&|header| header.magic = 0), fs::INVALID_NCA_SIGNATURE);
        assert_eq!(
            error(&|header| header.header_sign_1_key_generation = 2),
            fs::INVALID_NCA_HEADER1_SIGNATURE_KEY_GENERATION
        );
        assert_eq!(
            error(&|header| header.sdk_addon_version = 0x000A_FFFF),
            fs::UNSUPPORTED_SDK_VERSION
        );
        assert_eq!(
            error(&|header| header.key_index = 3),
            fs::INVALID_NCA_KEY_INDEX
        );
        archive.header.key_index = KEY_AREA_ENCRYPTION_KEY_INDEX_ZERO_KEY;
        archive.header.header_sign_1_key_generation = 1;
        open(archive.build()).unwrap();

        let mut file = archive.build_plaintext();
        file[0x340] ^= 1;
        encrypt_header(&mut file);
        assert_eq!(
            open(file).unwrap_err(),
            fs::NCA_HEADER_SIGNATURE1_VERIFICATION_FAILED
        );
        let mut file = archive.build_plaintext();
        file[0x4FF] ^= 1;
        encrypt_header(&mut file);
        assert_eq!(
            driver(open(file).unwrap()).open_storage(0).unwrap_err(),
            fs::NCA_FS_HEADER_HASH_VERIFICATION_FAILED
        );

        // Consoles for developers also take headers without encryption.
        let plaintext = archive.build_plaintext();
        assert_eq!(
            open(plaintext.clone()).unwrap_err(),
            fs::INVALID_NCA_SIGNATURE
        );
        let mut configuration = configuration();
        configuration.is_plaintext_header_available = true;
        let reader = NcaReader::new(shared(plaintext), &configuration).unwrap();
        assert_eq!(
            reader.header_encryption_type(),
            NcaHeaderEncryptionType::NONE
        );
        driver(reader).open_storage(0).unwrap();
        let reader = NcaReader::new(shared(archive.build()), &configuration).unwrap();
        assert_eq!(
            reader.header_encryption_type(),
            NcaHeaderEncryptionType::AUTO
        );
        assert_eq!(
            NcaReader::new(shared(vec![0; 0xC00]), &configuration).unwrap_err(),
            fs::INVALID_NCA_SIGNATURE
        );
    });
}

/// Archives with every kind of table, and the index of the section in them.
fn archives_with_tables(random: &mut Random) -> Vec<(Archive, usize)> {
    let content = random.content(0x1_0000);
    let mut archives = Vec::new();

    let mut archive = Archive::new();
    let mut header = NcaFsHeader::zeroed();
    let compressed = add_compression(&mut header, &content, random);
    let image = add_integrity(&mut header, &compressed, 14);
    header.encryption_type = NcaEncryptionType::NONE;
    archive.add_section(header, &image);
    let mut header = NcaFsHeader::zeroed();
    let image = add_sha256(&mut header, &content, 0x1000);
    header.encryption_type = NcaEncryptionType::NONE;
    archive.add_section(header, &image);
    archives.push((archive.clone(), 0));
    archives.push((archive, 1));

    for has_meta_hashes in [false, true] {
        let mut archive = Archive::new();
        let mut header = NcaFsHeader::zeroed();
        let mut old_image = vec![0; 0x4_0000];
        let new_image = add_integrity(&mut header, &content, 14);
        for (index, block) in old_image.chunks_mut(0x4000).enumerate() {
            if index % 3 != 0 && index * 0x4000 + 0x4000 <= new_image.len() {
                block.copy_from_slice(&new_image[index * 0x4000..][..0x4000]);
            }
        }
        let offset = archive.next_offset();
        let image = add_patch(&mut header, &old_image, &new_image, offset, has_meta_hashes);
        archive.add_section(header, &image);
        archives.push((archive, 0));

        let mut archive = Archive::new();
        let mut header = NcaFsHeader::zeroed();
        header.encryption_type = NcaEncryptionType::NONE;
        let holes = [0x2000..0x6000, 0x8000..0xC000];
        let offset = archive.next_offset();
        let image = add_holes(&mut header, &content, &holes, offset, has_meta_hashes);
        archive.add_section(header, &image);
        archives.push((archive, 0));
    }
    archives
}

/// Opens a section and reads all of it. Only checks that this ends without a panic.
fn read_section(archive: &Archive, index: usize) -> ams_results::Result {
    let mut context = NcaStorageContext::default();
    let driver = driver(open(archive.build())?);
    let opened = driver.open_storage_with_context(index, &mut context)?;
    let size = opened.storage.size()?.clamp(0, 0x4_0000);
    let mut buffer = vec![0; size as usize];
    let first = opened.storage.read(0, &mut buffer);
    let mut offset = 0;
    while offset < size {
        let end = (offset + 0x1234).min(size);
        let _ = opened
            .storage
            .read(offset, &mut buffer[offset as usize..end as usize]);
        let next = opened
            .splitter
            .query_appropriate_offset(offset, 0x4000, 0x4000);
        assert!(next.is_ok_and(|next| next > offset) || next.is_err());
        offset = end;
    }
    let _ = opened.storage.query_range(0, size);
    let _ = opened.storage.invalidate(0, i64::MAX);
    first
}

/// Wrong numbers in the header of a section whose hash is right.
#[test]
fn unusual_section_headers() {
    run(|| {
        let mut random = Random(6);
        for (archive, index) in archives_with_tables(&mut random) {
            read_section(&archive, index).unwrap_or_else(|error| {
                assert!(fs::INDIRECT_STORAGE_CORRUPTED.contains(error), "{error:?}");
            });
            let numbers = [0, 1, 7, 0xFF, 0x4000, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFF];
            for _ in 0..20 {
                let mut archive = archive.clone();
                let bytes = bytemuck::bytes_of_mut(&mut archive.fs_headers[index]);
                let words: &mut [u32] = bytemuck::cast_slice_mut(bytes);
                // Zeros in the header are where nothing is.
                let used: Vec<_> = (0..words.len())
                    .filter(|&index| words[index] != 0 || random.below(8) == 0)
                    .collect();
                for _ in 0..1 + random.below(2) {
                    let word = &mut words[used[random.below(used.len())]];
                    *word = match random.below(4) {
                        0 => random.next_u64() as u32,
                        1 => word.wrapping_add(0x10),
                        2 => word.wrapping_sub(0x4000),
                        _ => numbers[random.below(numbers.len())],
                    };
                }
                let _ = read_section(&archive, index);
            }
        }
    });
}

/// Damaged data. What the hashes protect is either right or an error.
#[test]
fn damaged_sections() {
    run(|| {
        let mut random = Random(7);
        for (archive, index) in archives_with_tables(&mut random) {
            for _ in 0..20 {
                let mut archive = archive.clone();
                let start = 0xC00;
                for _ in 0..1 + random.below(3) {
                    let offset = start + random.below(archive.file.len() - start);
                    archive.file[offset] = random.next_u64() as u8;
                }
                let _ = read_section(&archive, index);
            }
        }
    });
}
