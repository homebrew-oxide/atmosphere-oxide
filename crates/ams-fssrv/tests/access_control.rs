// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Permissions of programs. The numbers in the tables come from upstream.

use ams_fssrv::access_control::*;
use ams_results::fs;

/// The permissions that allow to read and to write something, as upstream answers for each of them.
const ACCESSIBILITIES: [(AccessibilityType, u64, u64); 48] = [
    (AccessibilityType::MountLogo, 0x8000_0000_0000_0801, 0),
    (
        AccessibilityType::MountContentMeta,
        0x8000_0000_0000_0801,
        0,
    ),
    (
        AccessibilityType::MountContentControl,
        0x8000_0000_0000_0801,
        0,
    ),
    (
        AccessibilityType::MountContentManual,
        0x8000_0000_0000_0801,
        0,
    ),
    (
        AccessibilityType::MountContentData,
        0x8000_0000_0000_0801,
        0,
    ),
    (
        AccessibilityType::MountApplicationPackage,
        0x8000_0000_0000_0801,
        0,
    ),
    (
        AccessibilityType::MountSaveDataStorage,
        0x8000_0000_0000_0000,
        0x8000_0000_0000_0000,
    ),
    (
        AccessibilityType::MountContentStorage,
        0x8000_0000_0000_0800,
        0x8000_0000_0000_0800,
    ),
    (
        AccessibilityType::MountImageAndVideoStorage,
        0x8000_0000_0000_1000,
        0x8000_0000_0000_1000,
    ),
    (
        AccessibilityType::MountCloudBackupWorkStorage,
        0x8000_0002_0000_0000,
        0x8000_0002_0000_0000,
    ),
    (
        AccessibilityType::MountCustomStorage,
        0x8000_0000_0000_0000,
        0x8000_0000_0000_0000,
    ),
    (
        AccessibilityType::MountBisCalibrationFile,
        0x8000_0000_0000_0084,
        0x8000_0000_0000_0084,
    ),
    (
        AccessibilityType::MountBisSafeMode,
        0x8000_0000_0000_0080,
        0x8000_0000_0000_0080,
    ),
    (
        AccessibilityType::MountBisUser,
        0x8000_0000_0000_8080,
        0x8000_0000_0000_8080,
    ),
    (
        AccessibilityType::MountBisSystem,
        0x8000_0000_0000_8080,
        0x8000_0000_0000_8080,
    ),
    (
        AccessibilityType::MountBisSystemProperEncryption,
        0x8000_0000_0000_0080,
        0x8000_0000_0000_0080,
    ),
    (
        AccessibilityType::MountBisSystemProperPartition,
        0x8000_0000_0000_8080,
        0x8000_0000_0000_8080,
    ),
    (
        AccessibilityType::MountSdCard,
        0xc000_0000_0020_0000,
        0xc000_0000_0020_0000,
    ),
    (AccessibilityType::MountGameCard, 0x8000_0000_0000_0010, 0),
    (
        AccessibilityType::MountDeviceSaveData,
        0x8000_0000_0004_0020,
        0x8000_0000_0004_0020,
    ),
    (
        AccessibilityType::MountSystemSaveData,
        0x8000_0000_0000_0028,
        0x8000_0000_0000_0028,
    ),
    (
        AccessibilityType::MountOthersSaveData,
        0x8000_0000_0000_0020,
        0x8000_0000_0000_0020,
    ),
    (
        AccessibilityType::MountOthersSystemSaveData,
        0x8000_0000_0000_0020,
        0x8000_0000_0000_0020,
    ),
    (
        AccessibilityType::OpenBisPartitionBootPartition1Root,
        0x8000_0000_0001_0082,
        0x8000_0000_0001_0082,
    ),
    (
        AccessibilityType::OpenBisPartitionBootPartition2Root,
        0x8000_0000_0001_0080,
        0x8000_0000_0001_0080,
    ),
    (
        AccessibilityType::OpenBisPartitionUserDataRoot,
        0x8000_0000_0000_0080,
        0x8000_0000_0000_0080,
    ),
    (
        AccessibilityType::OpenBisPartitionBootConfigAndPackage2Part1,
        0x8000_0000_0001_0080,
        0x8000_0000_0001_0080,
    ),
    (
        AccessibilityType::OpenBisPartitionBootConfigAndPackage2Part2,
        0x8000_0000_0001_0080,
        0x8000_0000_0001_0080,
    ),
    (
        AccessibilityType::OpenBisPartitionBootConfigAndPackage2Part3,
        0x8000_0000_0001_0080,
        0x8000_0000_0001_0080,
    ),
    (
        AccessibilityType::OpenBisPartitionBootConfigAndPackage2Part4,
        0x8000_0000_0001_0080,
        0x8000_0000_0001_0080,
    ),
    (
        AccessibilityType::OpenBisPartitionBootConfigAndPackage2Part5,
        0x8000_0000_0001_0080,
        0x8000_0000_0001_0080,
    ),
    (
        AccessibilityType::OpenBisPartitionBootConfigAndPackage2Part6,
        0x8000_0000_0001_0080,
        0x8000_0000_0001_0080,
    ),
    (
        AccessibilityType::OpenBisPartitionCalibrationBinary,
        0x8000_0000_0000_0084,
        0x8000_0000_0000_0084,
    ),
    (
        AccessibilityType::OpenBisPartitionCalibrationFile,
        0x8000_0000_0000_0084,
        0x8000_0000_0000_0084,
    ),
    (
        AccessibilityType::OpenBisPartitionSafeMode,
        0x8000_0000_0000_0080,
        0x8000_0000_0000_0080,
    ),
    (
        AccessibilityType::OpenBisPartitionUser,
        0x8000_0000_0000_0080,
        0x8000_0000_0000_0080,
    ),
    (
        AccessibilityType::OpenBisPartitionSystem,
        0x8000_0000_0000_0080,
        0x8000_0000_0000_0080,
    ),
    (
        AccessibilityType::OpenBisPartitionSystemProperEncryption,
        0x8000_0000_0000_0080,
        0x8000_0000_0000_0080,
    ),
    (
        AccessibilityType::OpenBisPartitionSystemProperPartition,
        0x8000_0000_0000_0080,
        0x8000_0000_0000_0080,
    ),
    (
        AccessibilityType::OpenSdCardStorage,
        0xc000_0000_0020_0000,
        0xc000_0000_0020_0000,
    ),
    (
        AccessibilityType::OpenGameCardStorage,
        0x8000_0000_0000_0100,
        0x8000_0000_0000_0100,
    ),
    (
        AccessibilityType::MountSystemDataPrivate,
        0x8000_0000_0010_0008,
        0,
    ),
    (
        AccessibilityType::MountHost,
        0xc000_0000_0040_0000,
        0xc000_0000_0040_0000,
    ),
    (
        AccessibilityType::MountRegisteredUpdatePartition,
        0x8000_0000_0001_0000,
        0,
    ),
    (
        AccessibilityType::MountSaveDataInternalStorage,
        0x8000_0000_0000_0000,
        0x8000_0000_0000_0000,
    ),
    (
        AccessibilityType::MountTemporaryDirectory,
        0xc000_0000_0000_0000,
        0xc000_0000_0000_0000,
    ),
    (
        AccessibilityType::MountAllBaseFileSystem,
        0x8000_0000_0000_0000,
        0x8000_0000_0000_0000,
    ),
    (AccessibilityType::NotMount, 0, 0),
];

/// The permissions that allow an operation, as upstream answers for each of them.
const OPERATIONS: [(OperationType, u64); 71] = [
    (OperationType::InvalidateBisCache, 0x8000_0000_0000_0080),
    (OperationType::EraseMmc, 0x8000_0000_0000_0080),
    (
        OperationType::GetGameCardDeviceCertificate,
        0x8000_0000_0000_0010,
    ),
    (OperationType::GetGameCardIdSet, 0x8000_0000_0000_0010),
    (OperationType::FinalizeGameCardDriver, 0x8000_0000_0000_0200),
    (OperationType::GetGameCardAsicInfo, 0x8000_0000_0000_0200),
    (OperationType::CreateSaveData, 0x8000_0000_0000_2020),
    (OperationType::DeleteSaveData, 0x8000_0000_0000_0060),
    (OperationType::CreateSystemSaveData, 0x8000_0000_0000_0028),
    (
        OperationType::CreateOthersSystemSaveData,
        0x8000_0000_0000_0020,
    ),
    (OperationType::DeleteSystemSaveData, 0x8000_0000_0000_4028),
    (OperationType::OpenSaveDataInfoReader, 0x8000_0000_0000_0060),
    (
        OperationType::OpenSaveDataInfoReaderForSystem,
        0x8000_0000_0000_4020,
    ),
    (
        OperationType::OpenSaveDataInfoReaderForInternal,
        0x8000_0000_0000_0040,
    ),
    (OperationType::OpenSaveDataMetaFile, 0x8000_0000_0002_0000),
    (OperationType::SetCurrentPosixTime, 0x8000_0000_0000_0400),
    (
        OperationType::ReadSaveDataFileSystemExtraData,
        0x8000_0000_0000_4060,
    ),
    (OperationType::SetGlobalAccessLogMode, 0x8000_0000_0008_0000),
    (OperationType::SetSpeedEmulationMode, 0x8000_0000_0008_0000),
    (OperationType::FillBis, 0xc000_0000_0080_0000),
    (OperationType::CorruptSaveData, 0xc000_0000_0100_0000),
    (OperationType::CorruptSystemSaveData, 0x8000_0000_0100_0060),
    (OperationType::VerifySaveData, 0x8000_0000_0000_0060),
    (OperationType::DebugSaveData, 0xc000_0000_0200_0000),
    (OperationType::FormatSdCard, 0x8000_0000_0400_0000),
    (OperationType::GetRightsId, 0x8000_0000_0800_0000),
    (OperationType::RegisterExternalKey, 0x8000_0000_1000_0000),
    (OperationType::SetEncryptionSeed, 0x8000_0000_0000_0800),
    (
        OperationType::WriteSaveDataFileSystemExtraDataTimeStamp,
        0x8000_0000_0000_0020,
    ),
    (
        OperationType::WriteSaveDataFileSystemExtraDataFlags,
        0x8000_0002_0000_4020,
    ),
    (
        OperationType::WriteSaveDataFileSystemExtraDataCommitId,
        0x8000_0000_0000_0020,
    ),
    (
        OperationType::WriteSaveDataFileSystemExtraDataAll,
        0x8000_0000_0000_0000,
    ),
    (OperationType::ExtendSaveData, 0x8000_0000_0000_2020),
    (OperationType::ExtendSystemSaveData, 0x8000_0000_0000_0028),
    (
        OperationType::ExtendOthersSystemSaveData,
        0x8000_0000_0000_0020,
    ),
    (
        OperationType::RegisterUpdatePartition,
        0x8000_0000_2000_0000,
    ),
    (
        OperationType::OpenSaveDataTransferManager,
        0x8000_0000_4000_0000,
    ),
    (
        OperationType::OpenSaveDataTransferManagerVersion2,
        0x8000_0002_0000_0000,
    ),
    (
        OperationType::OpenSaveDataTransferManagerForSaveDataRepair,
        0x8000_0002_0000_0000,
    ),
    (
        OperationType::OpenSaveDataTransferManagerForSaveDataRepairTool,
        0x8000_0000_0000_0000,
    ),
    (
        OperationType::OpenSaveDataTransferProhibiter,
        0x8000_0002_0000_2000,
    ),
    (OperationType::OpenSaveDataMover, 0x8000_0010_0000_0000),
    (OperationType::OpenBisWiper, 0x8000_0000_0000_0800),
    (
        OperationType::ListAccessibleSaveDataOwnerId,
        0x8000_0002_4000_2000,
    ),
    (OperationType::ControlMmcPatrol, 0x8000_0000_0000_0000),
    (
        OperationType::OverrideSaveDataTransferTokenSignVerificationKey,
        0x8000_0000_0000_0000,
    ),
    (
        OperationType::OpenSdCardDetectionEventNotifier,
        0x8000_0000_8020_0000,
    ),
    (
        OperationType::OpenGameCardDetectionEventNotifier,
        0x8000_0000_8000_0110,
    ),
    (
        OperationType::OpenSystemDataUpdateEventNotifier,
        0x8000_0000_0010_0008,
    ),
    (
        OperationType::NotifySystemDataUpdateEvent,
        0x8000_0000_0001_0000,
    ),
    (
        OperationType::OpenAccessFailureDetectionEventNotifier,
        0x8000_0001_0000_0000,
    ),
    (
        OperationType::GetAccessFailureDetectionEvent,
        0x8000_0001_0000_0000,
    ),
    (
        OperationType::IsAccessFailureDetected,
        0x8000_0001_0000_0000,
    ),
    (OperationType::ResolveAccessFailure, 0x8000_0001_0000_0000),
    (OperationType::AbandonAccessFailure, 0x8000_0001_0000_0000),
    (
        OperationType::QuerySaveDataInternalStorageTotalSize,
        0x8000_0000_4000_0000,
    ),
    (OperationType::GetSaveDataCommitId, 0x8000_0002_0000_0020),
    (OperationType::SetSdCardAccessibility, 0x8000_0000_0020_0000),
    (OperationType::SimulateDevice, 0xc000_0000_0000_0000),
    (
        OperationType::CreateSaveDataWithHashSalt,
        0x8000_0000_0000_0000,
    ),
    (
        OperationType::RegisterProgramIndexMapInfo,
        0x8000_0004_0000_0000,
    ),
    (OperationType::ChallengeCardExistence, 0x8000_0000_0000_0010),
    (OperationType::CreateOwnSaveData, 0x8000_0008_0000_0000),
    (OperationType::DeleteOwnSaveData, 0x8000_0008_0000_0000),
    (
        OperationType::ReadOwnSaveDataFileSystemExtraData,
        0x8000_0008_0000_0000,
    ),
    (OperationType::ExtendOwnSaveData, 0x8000_0008_0000_0000),
    (
        OperationType::OpenOwnSaveDataTransferProhibiter,
        0x8000_0008_0000_0000,
    ),
    (
        OperationType::FindOwnSaveDataWithFilter,
        0x8000_0008_0000_0000,
    ),
    (
        OperationType::OpenSaveDataTransferManagerForRepair,
        0x8000_0000_0000_0020,
    ),
    (OperationType::SetDebugConfiguration, 0x8000_0000_0000_0000),
    (OperationType::OpenDataStorageByPath, 0x8000_0000_0000_0000),
];

/// What a program asks for, with lists of programs whose contents and save data it uses.
fn data(flags: u64, content_owners: &[u64], save_data_owners: &[(u8, u64)]) -> Vec<u8> {
    const HEADER_SIZE: u32 = 0x1C;

    let mut contents = (content_owners.len() as u32).to_le_bytes().to_vec();
    contents.extend(content_owners.iter().flat_map(|id| id.to_le_bytes()));

    let mut save_data = (save_data_owners.len() as u32).to_le_bytes().to_vec();
    save_data.extend(
        save_data_owners
            .iter()
            .map(|(accessibility, _)| accessibility),
    );
    save_data.resize(save_data.len().next_multiple_of(4), 0);
    save_data.extend(save_data_owners.iter().flat_map(|(_, id)| id.to_le_bytes()));

    let mut data = vec![1, 0, 0, 0];
    data.extend(flags.to_le_bytes());
    let (contents_size, save_data_size) = (contents.len() as u32, save_data.len() as u32);
    for number in [
        HEADER_SIZE,
        contents_size,
        HEADER_SIZE + contents_size,
        save_data_size,
    ] {
        data.extend(number.to_le_bytes());
    }
    data.extend(contents);
    data.extend(save_data);
    data
}

/// What a program may ask for. The ranges are for contents and save data.
fn descriptor(flags: u64, ranges: [u64; 4], content_ids: &[u64], save_data_ids: &[u64]) -> Vec<u8> {
    let mut descriptor = vec![1, content_ids.len() as u8, save_data_ids.len() as u8, 0];
    let numbers = [&[flags], &ranges[..], content_ids, save_data_ids].concat();
    descriptor.extend(numbers.iter().flat_map(|number| number.to_le_bytes()));
    descriptor
}

fn with_flags(flags: u64) -> AccessControl {
    let descriptor = descriptor(u64::MAX, [0; 4], &[], &[]);
    let mask = AccessControlBits::all();
    AccessControl::with_mask(&data(flags, &[], &[]), &descriptor, mask).unwrap()
}

/// Returns the permissions that are enough on their own.
fn sufficient_bits(is_enough: impl Fn(&AccessControl) -> bool) -> u64 {
    (0..u64::BITS)
        .map(|bit| 1 << bit)
        .filter(|&bit| is_enough(&with_flags(bit)))
        .sum()
}

/// One test, because the flag for debugging is global.
#[test]
fn permissions_are_those_of_upstream() {
    for is_debug_flag_enabled in [true, false] {
        set_debug_flag_enabled(is_debug_flag_enabled);
        for (kind, read, write) in ACCESSIBILITIES {
            let is_allowed =
                is_debug_flag_enabled || kind != AccessibilityType::MountRegisteredUpdatePartition;
            let sufficient = |accessibility| {
                sufficient_bits(|control| control.accessibility_for(kind).contains(accessibility))
            };
            let expected = if is_allowed { (read, write) } else { (0, 0) };
            let found = (
                sufficient(Accessibility::READ),
                sufficient(Accessibility::WRITE),
            );
            assert_eq!(found, expected, "{kind:?}");
        }
        for (operation, bits) in OPERATIONS {
            let is_allowed =
                is_debug_flag_enabled || operation != OperationType::RegisterUpdatePartition;
            let expected = if is_allowed { bits } else { 0 };
            let found = sufficient_bits(|control| control.can_call(operation));
            assert_eq!(found, expected, "{operation:?}");
        }

        // Upstream has no answer for this one.
        let found = sufficient_bits(|control| control.can_call(OperationType::Debug));
        assert_eq!(found, AccessControlBits::FULL_PERMISSION.bits());

        let everything = descriptor(u64::MAX, [0; 4], &[], &[]);
        let control = AccessControl::new(&data(u64::MAX, &[], &[]), &everything).unwrap();
        let has_debug = control.bits().contains(AccessControlBits::DEBUG);
        assert_eq!(has_debug, is_debug_flag_enabled);
    }
}

#[test]
fn descriptor_limits_the_data() {
    let data = data(0b0110, &[1, 2, 7], &[(1, 1), (3, 2), (2, 7)]);
    let list = |descriptor: &[u8]| {
        let control = AccessControl::new(&data, descriptor).unwrap();
        let owners = control.save_data_owners().iter().map(|owner| owner.id);
        let owners: Vec<_> = owners.collect();
        (control.content_owners().to_vec(), owners)
    };

    // Without limits, everything is allowed. The order is the one of upstream.
    let control = AccessControl::new(&data, &descriptor(0b0011, [0; 4], &[], &[])).unwrap();
    assert_eq!(control.bits(), AccessControlBits::BOOT_MODE_CONTROL);
    assert_eq!(control.content_owners(), [7, 2, 1]);
    let expected = [(7, 2), (2, 3), (1, 1)].map(|(id, accessibility)| SaveDataOwnerInfo {
        id,
        accessibility: Accessibility::from_bits_retain(accessibility),
    });
    assert_eq!(control.save_data_owners(), expected);
    let of_owner = |id| control.accessibility_of_save_data_owned_by(id);
    assert_eq!(of_owner(1), Accessibility::READ);
    assert_eq!(of_owner(3), Accessibility::empty());

    let ranges = descriptor(0, [2, 6, 1, 2], &[], &[]);
    assert_eq!(list(&ranges), (vec![2], vec![2, 1]));
    let ids = descriptor(0, [2, 6, 1, 2], &[7, 8], &[1, 7]);
    assert_eq!(list(&ids), (vec![7], vec![7, 1]));
}

#[test]
fn damaged_data_gives_an_error() {
    let data = data(u64::MAX, &[1, 2], &[(3, 1), (3, 2), (3, 3)]);
    let descriptor = descriptor(u64::MAX, [0; 4], &[1], &[2]);
    let check = |data: &[u8], descriptor: &[u8]| AccessControl::new(data, descriptor).map(drop);
    assert_eq!(check(&data, &descriptor), Ok(()));

    for size in 1..data.len() {
        assert_eq!(check(&data[..size], &descriptor), Err(fs::INVALID_SIZE));
    }
    for size in 1..descriptor.len() {
        assert_eq!(check(&data, &descriptor[..size]), Err(fs::INVALID_SIZE));
    }
    // Offsets, sizes and counts that are larger than the data.
    for index in [0x0C, 0x10, 0x14, 0x18, 0x1C, 0x30] {
        let mut damaged = data.clone();
        damaged[index..index + 4].fill(0xFF);
        assert_eq!(check(&damaged, &descriptor), Err(fs::INVALID_SIZE));
    }

    // Nothing is allowed without data or with an unknown version.
    let mut other_version = data.clone();
    other_version[0] = 2;
    for (data, descriptor) in [
        (&[][..], &descriptor[..]),
        (&data, &[]),
        (&other_version, &descriptor),
    ] {
        let control = AccessControl::new(data, descriptor).unwrap();
        assert_eq!(control.bits(), AccessControlBits::empty());
        assert!(control.content_owners().is_empty() && control.save_data_owners().is_empty());
    }
}
