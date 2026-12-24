// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod common;

use ams_crypto::Digest as _;
use ams_ncm::meta::{
    AddOnContentMetaExtendedHeader, ContentMetaReader, DeltaMetaExtendedDataHeader, Digest,
    FirmwareVariationId, FirmwareVariationInfo, FragmentIndicator, FragmentSet, InstallContentInfo,
    InstallContentMetaReader, InstallContentMetaWriter, InstallState, PackagedContentMetaReader,
    PatchDeltaHeader, PatchDeltaHistory, PatchHistoryHeader, PatchMetaExtendedDataHeader,
    PatchMetaExtendedDataReader, PatchMetaExtendedHeader, SystemUpdateMetaExtendedDataReader,
    SystemUpdateMetaExtendedHeader,
};
use ams_ncm::{
    ContentInfo, ContentMetaAttributes, ContentMetaInfo, MAX_CLUSTER_SIZE, calculate_required_size,
    calculate_required_size_for_extension,
};
use ams_ncm_types::{
    ApplicationId, ContentId, ContentInstallType, ContentMetaKey, ContentMetaType, ContentType,
    DataPatchId, PatchId, StorageId,
};
use ams_results::ncm;
use bytemuck::{Zeroable, bytes_of, cast_slice};
use common::{PackagedMeta, content_id, content_info, packaged_content};

const APPLICATION: ApplicationId = ApplicationId(0x0100_0000_0001_0000);
const PATCH: PatchId = PatchId(0x0100_0000_0001_0800);

fn patch() -> PackagedMeta {
    let mut meta = PackagedMeta::new(
        ContentMetaKey::patch(PATCH, 3 << 16),
        &PatchMetaExtendedHeader {
            application_id: APPLICATION,
            required_system_version: 9,
            extended_data_size: 0,
            reserved: [0; 8],
        },
    );
    meta.contents = vec![
        packaged_content(1, 0x1000, ContentType::PROGRAM),
        packaged_content(2, 0x2000, ContentType::DELTA_FRAGMENT),
        packaged_content(3, 0x3000, ContentType::CONTROL),
    ];
    meta.digest = Digest([0xDD; 32]);
    meta
}

fn system_update(extended_data: Vec<u8>) -> PackagedMeta {
    let mut meta = PackagedMeta::new(
        ContentMetaKey::new(0x0100_0000_0000_0816, 5, ContentMetaType::SYSTEM_UPDATE),
        &SystemUpdateMetaExtendedHeader {
            extended_data_size: extended_data.len() as u32,
        },
    );
    meta.content_metas = vec![system_program(1), system_program(2)];
    meta.extended_data = extended_data;
    meta
}

fn system_program(id: u64) -> ContentMetaInfo {
    ContentMetaInfo::new(
        id,
        7,
        ContentMetaType::SYSTEM_PROGRAM,
        ContentMetaAttributes::empty(),
    )
}

#[test]
fn package_content_metas_have_all_lists() {
    let mut meta = patch();
    meta.content_metas = vec![system_program(1)];
    let data = meta.build();
    let reader = PackagedContentMetaReader::new(&data).unwrap();

    assert_eq!(reader.key(), ContentMetaKey::patch(PATCH, 3 << 16));
    assert_eq!(reader.application_id(), Some(APPLICATION));
    assert!(reader.contents().eq(meta.contents.iter().copied()));
    assert!(reader.content_metas().eq([system_program(1)]));
    assert_eq!(reader.count_delta_fragments(), 1);
    assert_eq!(reader.extended_data(), Ok(&[][..]));
    assert_eq!(reader.digest(), Ok(meta.digest));
    assert_eq!(reader.header().extended_data_offset(), data.len() - 32);
    assert!(reader.has_content(content_id(3)) && !reader.has_content(content_id(4)));
}

#[test]
fn contents_are_found_by_type_and_offset() {
    let mut meta = patch();
    for (content, id_offset) in meta.contents.iter_mut().zip([4, 0, 2]) {
        content.info = content_info(id_offset, 1, ContentType::PROGRAM, id_offset);
    }
    let data = meta.build();
    let reader = PackagedContentMetaReader::new(&data).unwrap();

    let id = |content: Option<ams_ncm::meta::PackagedContentInfo>| {
        content.map(|content| content.info.content_id)
    };
    assert_eq!(
        id(reader.content_by_type(ContentType::PROGRAM)),
        Some(content_id(0))
    );
    assert_eq!(
        id(reader.content_by_type_and_id_offset(ContentType::PROGRAM, 2)),
        Some(content_id(2))
    );
    assert_eq!(
        id(reader.content_by_type_and_id_offset(ContentType::PROGRAM, 3)),
        None
    );
    assert_eq!(id(reader.content_by_type(ContentType::DATA)), None);
}

#[test]
fn short_content_metas_are_refused() {
    let mut meta = system_update(vec![1; 0x20]);
    meta.contents = patch().contents;
    let data = meta.build();
    let digest = data.len() - 32;
    let extended_data = digest - 0x20;

    for size in 0..extended_data {
        assert_eq!(
            PackagedContentMetaReader::new(&data[..size]).map(|_| ()),
            Err(ncm::INVALID_CONTENT_META_FILE_SIZE),
            "{size:#x}"
        );
    }
    let reader = PackagedContentMetaReader::new(&data[..digest - 1]).unwrap();
    assert_eq!(
        reader.extended_data(),
        Err(ncm::INVALID_CONTENT_META_FILE_SIZE)
    );
    let reader = PackagedContentMetaReader::new(&data[..data.len() - 1]).unwrap();
    assert!(reader.extended_data().is_ok());
    assert_eq!(reader.digest(), Err(ncm::INVALID_CONTENT_META_FILE_SIZE));
}

#[test]
fn damaged_headers_do_not_panic() {
    let data = system_update(vec![1; 0x40]).build();
    for offset in 0..data.len() {
        for value in [0x01, 0x7F, 0x80, 0xFF] {
            let mut data = data.clone();
            data[offset] ^= value;
            let Ok(reader) = PackagedContentMetaReader::new(&data) else {
                continue;
            };
            let _ = reader.digest();
            let _ = reader.to_content_meta(&ContentInfo::default());
            if let Ok(extended_data) = reader.extended_data() {
                if let Ok(variations) = SystemUpdateMetaExtendedDataReader::new(extended_data) {
                    for index in 0..variations.variation_count().min(4) {
                        let _ = variations.variation_id(index);
                        let _ = variations.content_metas(index).map(Iterator::count);
                    }
                }
                if let Ok(mut patch) = PatchMetaExtendedDataReader::new(extended_data) {
                    let _ = patch.find_delta(0, 0);
                    let _ = patch.fragment_indicator(0, 0, 0);
                    let _ = patch.history_content_info(0, 0);
                }
            }
        }
    }
}

#[test]
fn old_add_on_contents_have_a_shorter_extended_header() {
    let header = AddOnContentMetaExtendedHeader {
        application_id: APPLICATION,
        required_application_version: 4,
        content_accessibilities: 1,
        padding: [0; 3],
        data_patch_id: DataPatchId(0x55),
    };
    let key = ContentMetaKey::new(0x0100_0000_0001_1001, 0, ContentMetaType::ADD_ON_CONTENT);
    let mut meta = PackagedMeta::new(key, &header);
    let data = meta.build();
    let reader = PackagedContentMetaReader::new(&data).unwrap();
    assert_eq!(
        reader.extended_header::<AddOnContentMetaExtendedHeader>(),
        header
    );

    meta.extended_header.truncate(0x10);
    let data = meta.build();
    let reader = PackagedContentMetaReader::new(&data).unwrap();
    assert_eq!(
        reader.extended_header::<AddOnContentMetaExtendedHeader>(),
        AddOnContentMetaExtendedHeader {
            data_patch_id: DataPatchId(0),
            ..header
        }
    );
    assert_eq!(reader.application_id(), Some(APPLICATION));
}

#[test]
fn packages_become_installations_and_then_entries_of_the_database() {
    let mut meta = patch();
    meta.content_metas = vec![system_program(1)];
    let package = meta.build();
    let package = PackagedContentMetaReader::new(&package).unwrap();

    let meta_info = content_info(9, 0x400, ContentType::META, 0);
    let install = package
        .to_install_content_meta(&InstallContentInfo::new(meta_info, ContentMetaType::PATCH))
        .unwrap();
    let reader = InstallContentMetaReader::new(&install).unwrap();
    assert_eq!(reader.key(), package.key());
    let contents: Vec<_> = reader.contents().collect();
    let ids = |infos: &[ContentInfo]| -> Vec<ContentId> {
        infos.iter().map(|info| info.content_id).collect()
    };
    // The piece of a difference is not part of a complete installation.
    let infos: Vec<_> = contents.iter().map(|content| content.info).collect();
    assert_eq!(ids(&infos), [content_id(9), content_id(1), content_id(3)]);
    assert!(!contents[0].verify_digest());
    assert!(contents[1].verify_digest());
    assert_eq!(contents[1].digest, Digest([1; 32]));
    assert_eq!(contents[1].meta_type, ContentMetaType::PATCH);
    assert!(reader.content_metas().eq([system_program(1)]));
    assert_eq!(
        reader.calculate_content_required_size(),
        [0x400, 0x1000, 0x3000]
            .map(|size| calculate_required_size(size, MAX_CLUSTER_SIZE))
            .iter()
            .sum::<i64>()
    );

    for database in [
        reader.to_content_meta().unwrap(),
        package.to_content_meta(&meta_info).unwrap(),
    ] {
        let reader = ContentMetaReader::new(&database).unwrap();
        assert!(reader.contents().eq(infos.iter().copied()));
        assert!(reader.content_metas().eq([system_program(1)]));
        assert_eq!(
            reader.application_id_of(package.key()),
            Some(APPLICATION),
            "the extended header is kept"
        );
    }
}

#[test]
fn installations_keep_their_progress() {
    let package = patch().build();
    let package = PackagedContentMetaReader::new(&package).unwrap();
    let meta_info = InstallContentInfo::new(ContentInfo::default(), ContentMetaType::PATCH);
    let mut data = package.to_install_content_meta(&meta_info).unwrap();

    let content = b"a content that is longer than one block of the hash, so that some of it stays";
    let mut writer = InstallContentMetaWriter::new(&mut data).unwrap();
    writer.set_storage_id(StorageId::SD_CARD);
    let mut index = 0;
    let result = writer.update_contents(|info| {
        index += 1;
        if index != 2 {
            return Ok(());
        }
        assert_eq!(info.sha256().buffered(), 0);
        let mut hash = ams_crypto::Sha256::new();
        hash.update(&content[..70]);
        info.save_sha256(&hash);
        info.install_state = InstallState::PREPARED;
        info.written = 70;
        info.set_temporary(true);
        Err(ncm::INSTALL_TASK_CANCELLED.error())
    });
    // The changes stay, and nothing after the error changes.
    assert_eq!(result, Err(ncm::INSTALL_TASK_CANCELLED.error()));
    assert_eq!(index, 2);

    let reader = InstallContentMetaReader::new(&data).unwrap();
    assert_eq!(reader.storage_id(), StorageId::SD_CARD);
    let info = reader.contents().nth(1).unwrap();
    assert_eq!(info.install_state, InstallState::PREPARED);
    assert!(info.is_temporary());
    let mut hash = info.sha256();
    hash.update(&content[70..]);
    assert_eq!(hash.finish(), ams_crypto::sha256(content));
}

#[test]
fn damaged_hash_sizes_do_not_panic() {
    let mut info = InstallContentInfo::zeroed();
    let bytes = bytemuck::bytes_of_mut(&mut info);
    bytes[0x88..0x90].fill(0xFF);
    let _ = info.sha256();
}

fn delta(source_version: u32, fragment_set_count: u16, content_count: u16) -> PatchDeltaHeader {
    PatchDeltaHeader {
        delta: DeltaMetaExtendedDataHeader {
            source_id: PATCH,
            destination_id: PATCH,
            source_version,
            destination_version: 3 << 16,
            fragment_set_count,
            reserved: [0; 6],
        },
        content_count,
        reserved: [0; 6],
    }
}

fn fragment_set(fragment_count: u16) -> FragmentSet {
    let mut set = FragmentSet::default();
    set.fragment_count = fragment_count;
    set.set_destination_size(0x1234_5678_9ABC);
    set
}

/// Two histories, one delta history, two deltas, three fragment sets with 2, 0 and 3 fragments.
fn patch_extended_data() -> Vec<u8> {
    let header = PatchMetaExtendedDataHeader {
        history_count: 2,
        delta_history_count: 1,
        delta_count: 2,
        fragment_set_count: 3,
        history_content_total_count: 3,
        delta_content_total_count: 4,
        reserved: [0; 4],
    };
    let history = |version, content_count| PatchHistoryHeader {
        key: ContentMetaKey::patch(PATCH, version),
        content_count,
        ..Default::default()
    };
    let delta_history = PatchDeltaHistory {
        download_size: 0x1234,
        ..Default::default()
    };
    let indicators: Vec<_> = (0..5)
        .map(|index| FragmentIndicator {
            content_info_index: index,
            fragment_index: index * 10,
        })
        .collect();
    [
        bytes_of(&header),
        cast_slice(&[history(1, 1), history(2, 2)]),
        bytes_of(&delta_history),
        cast_slice(&[delta(1 << 16, 1, 1), delta(2 << 16, 2, 3)]),
        cast_slice(&[fragment_set(2), fragment_set(0), fragment_set(3)]),
        cast_slice(&[1, 2, 3].map(|number| content_info(number, 1, ContentType::PROGRAM, 0))),
        cast_slice(&[
            packaged_content(11, 1, ContentType::DELTA_FRAGMENT),
            packaged_content(12, 1, ContentType::META),
            packaged_content(13, 1, ContentType::DELTA_FRAGMENT),
            packaged_content(14, 1, ContentType::DELTA_FRAGMENT),
        ]),
        cast_slice(&indicators),
    ]
    .concat()
}

#[test]
fn extended_data_of_patches_are_read_in_any_order() {
    let data = patch_extended_data();
    let mut reader = PatchMetaExtendedDataReader::new(&data[..]).unwrap();

    assert_eq!(reader.history_header(1).unwrap().key.version, 2);
    assert_eq!(reader.delta_history(0).unwrap().download_size, 0x1234);
    assert_eq!(reader.delta_header(1), Ok(delta(2 << 16, 2, 3)));
    for (history, index, number) in [(1, 1, 3), (0, 0, 1), (1, 0, 2)] {
        let info = reader.history_content_info(history, index).unwrap();
        assert_eq!(info.content_id, content_id(number));
    }
    for (delta, index, number) in [(1, 2, 14), (0, 0, 11), (1, 0, 12)] {
        let content = reader.delta_content_info(delta, index).unwrap();
        assert_eq!(content.info.content_id, content_id(number));
    }
    for (delta, fragment_set, index, number) in [(1, 1, 2, 4), (0, 0, 1, 1), (1, 1, 0, 2)] {
        let indicator = reader
            .fragment_indicator(delta, fragment_set, index)
            .unwrap();
        assert_eq!(indicator.content_info_index, number);
        assert_eq!(
            reader.find_fragment_indicator(delta, fragment_set, indicator.fragment_index),
            Ok(indicator)
        );
    }

    assert_eq!(
        reader.find_fragment_indicator(1, 0, 0),
        Err(ncm::FRAGMENT_INDICATOR_NOT_FOUND)
    );
    let set = reader.fragment_set(1, 1).unwrap();
    assert_eq!(
        (set.source_size(), set.destination_size()),
        (0, 0x1234_5678_9ABC)
    );
    assert_eq!(reader.fragment_set(0, 1), Err(ncm::INVALID_OFFSET));
    assert_eq!(reader.delta_header(2), Err(ncm::INVALID_OFFSET));
    assert_eq!(reader.find_delta(2 << 16, 3 << 16), Ok(1));
    assert_eq!(reader.find_delta(0, 3 << 16), Ok(0));
    assert_eq!(reader.find_delta(1 << 16, 1), Err(ncm::DELTA_NOT_FOUND));
}

#[test]
fn installations_of_a_difference_have_only_its_fragments() {
    let package = patch().build();
    let package = PackagedContentMetaReader::new(&package).unwrap();
    let data = patch_extended_data();
    let mut extended_data = PatchMetaExtendedDataReader::new(&data[..]).unwrap();
    let meta = InstallContentInfo::new(
        content_info(9, 0x400, ContentType::META, 0),
        ContentMetaType::PATCH,
    );

    let install = package
        .to_fragment_only_install_content_meta(&meta, &mut extended_data, 2 << 16)
        .unwrap();
    let reader = InstallContentMetaReader::new(&install).unwrap();
    assert_eq!(
        reader.header().install_type,
        ContentInstallType::FRAGMENT_ONLY
    );
    assert!(
        reader
            .contents()
            .map(|content| content.content_id())
            .eq([9, 13, 14].map(content_id))
    );
    assert_eq!(
        package.to_fragment_only_install_content_meta(&meta, &mut extended_data, 5),
        Err(ncm::DELTA_NOT_FOUND)
    );
}

#[test]
fn system_updates_differ_between_kinds_of_consoles() {
    let extended_data = |version: u32| {
        [
            cast_slice(&[version, 3, 10, 11, 12]),
            cast_slice(&[
                FirmwareVariationInfo::new(false, 1),
                FirmwareVariationInfo::new(true, 0),
                FirmwareVariationInfo::new(false, 2),
            ]),
            cast_slice(&[3, 4, 5].map(system_program)),
        ]
        .concat()
    };
    let data = system_update(extended_data(2)).build();
    let reader = PackagedContentMetaReader::new(&data).unwrap();
    let variations =
        SystemUpdateMetaExtendedDataReader::new(reader.extended_data().unwrap()).unwrap();
    assert_eq!(variations.variation_count(), 3);
    assert_eq!(variations.variation_id(2), Ok(FirmwareVariationId(12)));
    assert_eq!(variations.refers_to_base(0), Ok(false));
    assert_eq!(variations.refers_to_base(1), Ok(true));
    assert!(
        variations
            .content_metas(2)
            .unwrap()
            .eq([4, 5].map(system_program))
    );
    assert_eq!(
        variations.variation_id(3),
        Err(ncm::INVALID_FIRMWARE_VARIATION)
    );

    let data = extended_data(1);
    let variations = SystemUpdateMetaExtendedDataReader::new(&data).unwrap();
    assert_eq!(variations.refers_to_base(0), Ok(true));
    let variations = SystemUpdateMetaExtendedDataReader::new(&data[..data.len() - 1]).unwrap();
    assert_eq!(
        variations.content_metas(2).map(Iterator::count),
        Err(ncm::INVALID_CONTENT_META_FILE_SIZE)
    );
}

#[test]
fn required_sizes_count_clusters_and_the_encryption_header() {
    const GIGABYTE: i64 = 1 << 30;
    assert_eq!(calculate_required_size(0, 0x4000), 0x4000 + 4 * 0x4000);
    assert_eq!(
        calculate_required_size(4 * GIGABYTE, 0x4000),
        4 * GIGABYTE + 0x4000 + 5 * 0x4000
    );
    assert_eq!(calculate_required_size_for_extension(1, 0x4000), 0x4001);
}
