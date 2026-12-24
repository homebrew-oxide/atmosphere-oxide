// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use bitflags::bitflags;

bitflags! {
    /// What a program may do, as `main.npdm` has it.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct AccessControlBits: u64 {
        const APPLICATION_INFO = 1 << 0;
        const BOOT_MODE_CONTROL = 1 << 1;
        const CALIBRATION = 1 << 2;
        const SYSTEM_SAVE_DATA = 1 << 3;
        const GAME_CARD = 1 << 4;
        const SAVE_DATA_BACK_UP = 1 << 5;
        const SAVE_DATA_MANAGEMENT = 1 << 6;
        const BIS_ALL_RAW = 1 << 7;
        const GAME_CARD_RAW = 1 << 8;
        const GAME_CARD_PRIVATE = 1 << 9;
        const SET_TIME = 1 << 10;
        const CONTENT_MANAGER = 1 << 11;
        const IMAGE_MANAGER = 1 << 12;
        const CREATE_SAVE_DATA = 1 << 13;
        const SYSTEM_SAVE_DATA_MANAGEMENT = 1 << 14;
        const BIS_FILE_SYSTEM = 1 << 15;
        const SYSTEM_UPDATE = 1 << 16;
        const SAVE_DATA_META = 1 << 17;
        const DEVICE_SAVE_DATA = 1 << 18;
        const SETTINGS_CONTROL = 1 << 19;
        const SYSTEM_DATA = 1 << 20;
        const SD_CARD = 1 << 21;
        const HOST = 1 << 22;
        const FILL_BIS = 1 << 23;
        const CORRUPT_SAVE_DATA = 1 << 24;
        const SAVE_DATA_FOR_DEBUG = 1 << 25;
        const FORMAT_SD_CARD = 1 << 26;
        const GET_RIGHTS_ID = 1 << 27;
        const REGISTER_EXTERNAL_KEY = 1 << 28;
        const REGISTER_UPDATE_PARTITION = 1 << 29;
        const SAVE_DATA_TRANSFER = 1 << 30;
        const DEVICE_DETECTION = 1 << 31;
        const ACCESS_FAILURE_RESOLUTION = 1 << 32;
        const SAVE_DATA_TRANSFER_VERSION2 = 1 << 33;
        const REGISTER_PROGRAM_INDEX_MAP_INFO = 1 << 34;
        const CREATE_OWN_SAVE_DATA = 1 << 35;
        const MOVE_CACHE_STORAGE = 1 << 36;
        const DEBUG = 1 << 62;
        const FULL_PERMISSION = 1 << 63;
        const _ = !0;
    }
}

/// What a program can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum AccessibilityType {
    MountLogo,
    MountContentMeta,
    MountContentControl,
    MountContentManual,
    MountContentData,
    MountApplicationPackage,
    MountSaveDataStorage,
    MountContentStorage,
    MountImageAndVideoStorage,
    MountCloudBackupWorkStorage,
    MountCustomStorage,
    MountBisCalibrationFile,
    MountBisSafeMode,
    MountBisUser,
    MountBisSystem,
    MountBisSystemProperEncryption,
    MountBisSystemProperPartition,
    MountSdCard,
    MountGameCard,
    MountDeviceSaveData,
    MountSystemSaveData,
    MountOthersSaveData,
    MountOthersSystemSaveData,
    OpenBisPartitionBootPartition1Root,
    OpenBisPartitionBootPartition2Root,
    OpenBisPartitionUserDataRoot,
    OpenBisPartitionBootConfigAndPackage2Part1,
    OpenBisPartitionBootConfigAndPackage2Part2,
    OpenBisPartitionBootConfigAndPackage2Part3,
    OpenBisPartitionBootConfigAndPackage2Part4,
    OpenBisPartitionBootConfigAndPackage2Part5,
    OpenBisPartitionBootConfigAndPackage2Part6,
    OpenBisPartitionCalibrationBinary,
    OpenBisPartitionCalibrationFile,
    OpenBisPartitionSafeMode,
    OpenBisPartitionUser,
    OpenBisPartitionSystem,
    OpenBisPartitionSystemProperEncryption,
    OpenBisPartitionSystemProperPartition,
    OpenSdCardStorage,
    OpenGameCardStorage,
    MountSystemDataPrivate,
    MountHost,
    MountRegisteredUpdatePartition,
    MountSaveDataInternalStorage,
    MountTemporaryDirectory,
    MountAllBaseFileSystem,
    NotMount,
}

/// What a program can do without opening something first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum OperationType {
    InvalidateBisCache,
    EraseMmc,
    GetGameCardDeviceCertificate,
    GetGameCardIdSet,
    FinalizeGameCardDriver,
    GetGameCardAsicInfo,
    CreateSaveData,
    DeleteSaveData,
    CreateSystemSaveData,
    CreateOthersSystemSaveData,
    DeleteSystemSaveData,
    OpenSaveDataInfoReader,
    OpenSaveDataInfoReaderForSystem,
    OpenSaveDataInfoReaderForInternal,
    OpenSaveDataMetaFile,
    SetCurrentPosixTime,
    ReadSaveDataFileSystemExtraData,
    SetGlobalAccessLogMode,
    SetSpeedEmulationMode,
    Debug,
    FillBis,
    CorruptSaveData,
    CorruptSystemSaveData,
    VerifySaveData,
    DebugSaveData,
    FormatSdCard,
    GetRightsId,
    RegisterExternalKey,
    SetEncryptionSeed,
    WriteSaveDataFileSystemExtraDataTimeStamp,
    WriteSaveDataFileSystemExtraDataFlags,
    WriteSaveDataFileSystemExtraDataCommitId,
    WriteSaveDataFileSystemExtraDataAll,
    ExtendSaveData,
    ExtendSystemSaveData,
    ExtendOthersSystemSaveData,
    RegisterUpdatePartition,
    OpenSaveDataTransferManager,
    OpenSaveDataTransferManagerVersion2,
    OpenSaveDataTransferManagerForSaveDataRepair,
    OpenSaveDataTransferManagerForSaveDataRepairTool,
    OpenSaveDataTransferProhibiter,
    OpenSaveDataMover,
    OpenBisWiper,
    ListAccessibleSaveDataOwnerId,
    ControlMmcPatrol,
    OverrideSaveDataTransferTokenSignVerificationKey,
    OpenSdCardDetectionEventNotifier,
    OpenGameCardDetectionEventNotifier,
    OpenSystemDataUpdateEventNotifier,
    NotifySystemDataUpdateEvent,
    OpenAccessFailureDetectionEventNotifier,
    GetAccessFailureDetectionEvent,
    IsAccessFailureDetected,
    ResolveAccessFailure,
    AbandonAccessFailure,
    QuerySaveDataInternalStorageTotalSize,
    GetSaveDataCommitId,
    SetSdCardAccessibility,
    SimulateDevice,
    CreateSaveDataWithHashSalt,
    RegisterProgramIndexMapInfo,
    ChallengeCardExistence,
    CreateOwnSaveData,
    DeleteOwnSaveData,
    ReadOwnSaveDataFileSystemExtraData,
    ExtendOwnSaveData,
    OpenOwnSaveDataTransferProhibiter,
    FindOwnSaveDataWithFilter,
    OpenSaveDataTransferManagerForRepair,
    SetDebugConfiguration,
    OpenDataStorageByPath,
}

macro_rules! bits {
    ($($name:ident)|*) => {
        AccessControlBits::FULL_PERMISSION$(.union(AccessControlBits::$name))*
    };
}

/// Full permission is not enough either.
const NEVER: AccessControlBits = AccessControlBits::empty();

const fn both(bits: AccessControlBits) -> (AccessControlBits, AccessControlBits) {
    (bits, bits)
}

impl AccessibilityType {
    /// Returns the bits for reading and those for writing. One of them is enough.
    pub const fn required_bits(self) -> (AccessControlBits, AccessControlBits) {
        match self {
            Self::MountLogo
            | Self::MountContentMeta
            | Self::MountContentControl
            | Self::MountContentManual
            | Self::MountContentData
            | Self::MountApplicationPackage => (bits!(APPLICATION_INFO | CONTENT_MANAGER), NEVER),
            Self::MountSaveDataStorage
            | Self::MountCustomStorage
            | Self::MountSaveDataInternalStorage
            | Self::MountAllBaseFileSystem => both(bits!()),
            Self::NotMount => both(NEVER),
            Self::MountContentStorage => both(bits!(CONTENT_MANAGER)),
            Self::MountImageAndVideoStorage => both(bits!(IMAGE_MANAGER)),
            Self::MountCloudBackupWorkStorage => both(bits!(SAVE_DATA_TRANSFER_VERSION2)),
            Self::MountBisCalibrationFile
            | Self::OpenBisPartitionCalibrationBinary
            | Self::OpenBisPartitionCalibrationFile => both(bits!(CALIBRATION | BIS_ALL_RAW)),
            Self::MountBisSafeMode
            | Self::MountBisSystemProperEncryption
            | Self::OpenBisPartitionUserDataRoot
            | Self::OpenBisPartitionSafeMode
            | Self::OpenBisPartitionUser
            | Self::OpenBisPartitionSystem
            | Self::OpenBisPartitionSystemProperEncryption
            | Self::OpenBisPartitionSystemProperPartition => both(bits!(BIS_ALL_RAW)),
            Self::MountBisUser | Self::MountBisSystem | Self::MountBisSystemProperPartition => {
                both(bits!(BIS_ALL_RAW | BIS_FILE_SYSTEM))
            }
            Self::MountSdCard | Self::OpenSdCardStorage => both(bits!(SD_CARD | DEBUG)),
            Self::MountGameCard => (bits!(GAME_CARD), NEVER),
            Self::MountDeviceSaveData => both(bits!(SAVE_DATA_BACK_UP | DEVICE_SAVE_DATA)),
            Self::MountSystemSaveData => both(bits!(SYSTEM_SAVE_DATA | SAVE_DATA_BACK_UP)),
            Self::MountOthersSaveData | Self::MountOthersSystemSaveData => {
                both(bits!(SAVE_DATA_BACK_UP))
            }
            Self::OpenBisPartitionBootPartition1Root => {
                both(bits!(BOOT_MODE_CONTROL | BIS_ALL_RAW | SYSTEM_UPDATE))
            }
            Self::OpenBisPartitionBootPartition2Root
            | Self::OpenBisPartitionBootConfigAndPackage2Part1
            | Self::OpenBisPartitionBootConfigAndPackage2Part2
            | Self::OpenBisPartitionBootConfigAndPackage2Part3
            | Self::OpenBisPartitionBootConfigAndPackage2Part4
            | Self::OpenBisPartitionBootConfigAndPackage2Part5
            | Self::OpenBisPartitionBootConfigAndPackage2Part6 => {
                both(bits!(BIS_ALL_RAW | SYSTEM_UPDATE))
            }
            Self::OpenGameCardStorage => both(bits!(GAME_CARD_RAW)),
            Self::MountSystemDataPrivate => (bits!(SYSTEM_SAVE_DATA | SYSTEM_DATA), NEVER),
            Self::MountHost => both(bits!(HOST | DEBUG)),
            Self::MountRegisteredUpdatePartition => (bits!(SYSTEM_UPDATE), NEVER),
            Self::MountTemporaryDirectory => both(bits!(DEBUG)),
        }
    }
}

impl OperationType {
    /// Returns the bits that allow this. One of them is enough.
    ///
    /// Upstream has none for [`Debug`](Self::Debug) and ends the program when somebody asks. Here
    /// only full permission allows it.
    pub const fn required_bits(self) -> AccessControlBits {
        match self {
            Self::InvalidateBisCache | Self::EraseMmc => bits!(BIS_ALL_RAW),
            Self::GetGameCardDeviceCertificate
            | Self::GetGameCardIdSet
            | Self::ChallengeCardExistence => bits!(GAME_CARD),
            Self::FinalizeGameCardDriver | Self::GetGameCardAsicInfo => bits!(GAME_CARD_PRIVATE),
            Self::CreateSaveData | Self::ExtendSaveData => {
                bits!(SAVE_DATA_BACK_UP | CREATE_SAVE_DATA)
            }
            Self::DeleteSaveData | Self::OpenSaveDataInfoReader | Self::VerifySaveData => {
                bits!(SAVE_DATA_BACK_UP | SAVE_DATA_MANAGEMENT)
            }
            Self::CreateSystemSaveData | Self::ExtendSystemSaveData => {
                bits!(SYSTEM_SAVE_DATA | SAVE_DATA_BACK_UP)
            }
            Self::CreateOthersSystemSaveData
            | Self::WriteSaveDataFileSystemExtraDataTimeStamp
            | Self::WriteSaveDataFileSystemExtraDataCommitId
            | Self::ExtendOthersSystemSaveData
            | Self::OpenSaveDataTransferManagerForRepair => bits!(SAVE_DATA_BACK_UP),
            Self::DeleteSystemSaveData => {
                bits!(SYSTEM_SAVE_DATA | SAVE_DATA_BACK_UP | SYSTEM_SAVE_DATA_MANAGEMENT)
            }
            Self::OpenSaveDataInfoReaderForSystem => {
                bits!(SAVE_DATA_BACK_UP | SYSTEM_SAVE_DATA_MANAGEMENT)
            }
            Self::OpenSaveDataInfoReaderForInternal => bits!(SAVE_DATA_MANAGEMENT),
            Self::OpenSaveDataMetaFile => bits!(SAVE_DATA_META),
            Self::SetCurrentPosixTime => bits!(SET_TIME),
            Self::ReadSaveDataFileSystemExtraData => {
                bits!(SAVE_DATA_BACK_UP | SAVE_DATA_MANAGEMENT | SYSTEM_SAVE_DATA_MANAGEMENT)
            }
            Self::SetGlobalAccessLogMode | Self::SetSpeedEmulationMode => bits!(SETTINGS_CONTROL),
            Self::FillBis => bits!(FILL_BIS | DEBUG),
            Self::CorruptSaveData => bits!(CORRUPT_SAVE_DATA | DEBUG),
            Self::CorruptSystemSaveData => {
                bits!(SAVE_DATA_BACK_UP | SAVE_DATA_MANAGEMENT | CORRUPT_SAVE_DATA)
            }
            Self::DebugSaveData => bits!(SAVE_DATA_FOR_DEBUG | DEBUG),
            Self::FormatSdCard => bits!(FORMAT_SD_CARD),
            Self::GetRightsId => bits!(GET_RIGHTS_ID),
            Self::RegisterExternalKey => bits!(REGISTER_EXTERNAL_KEY),
            Self::SetEncryptionSeed | Self::OpenBisWiper => bits!(CONTENT_MANAGER),
            Self::WriteSaveDataFileSystemExtraDataFlags => {
                bits!(SAVE_DATA_BACK_UP | SYSTEM_SAVE_DATA_MANAGEMENT | SAVE_DATA_TRANSFER_VERSION2)
            }
            Self::WriteSaveDataFileSystemExtraDataAll
            | Self::OpenSaveDataTransferManagerForSaveDataRepairTool
            | Self::ControlMmcPatrol
            | Self::OverrideSaveDataTransferTokenSignVerificationKey
            | Self::CreateSaveDataWithHashSalt
            | Self::SetDebugConfiguration
            | Self::OpenDataStorageByPath
            | Self::Debug => bits!(),
            Self::RegisterUpdatePartition => bits!(REGISTER_UPDATE_PARTITION),
            Self::OpenSaveDataTransferManager | Self::QuerySaveDataInternalStorageTotalSize => {
                bits!(SAVE_DATA_TRANSFER)
            }
            Self::OpenSaveDataTransferManagerVersion2
            | Self::OpenSaveDataTransferManagerForSaveDataRepair => {
                bits!(SAVE_DATA_TRANSFER_VERSION2)
            }
            Self::OpenSaveDataTransferProhibiter => {
                bits!(CREATE_SAVE_DATA | SAVE_DATA_TRANSFER_VERSION2)
            }
            Self::OpenSaveDataMover => bits!(MOVE_CACHE_STORAGE),
            Self::ListAccessibleSaveDataOwnerId => {
                bits!(CREATE_SAVE_DATA | SAVE_DATA_TRANSFER | SAVE_DATA_TRANSFER_VERSION2)
            }
            Self::OpenSdCardDetectionEventNotifier => bits!(SD_CARD | DEVICE_DETECTION),
            Self::OpenGameCardDetectionEventNotifier => {
                bits!(GAME_CARD | GAME_CARD_RAW | DEVICE_DETECTION)
            }
            Self::OpenSystemDataUpdateEventNotifier => bits!(SYSTEM_SAVE_DATA | SYSTEM_DATA),
            Self::NotifySystemDataUpdateEvent => bits!(SYSTEM_UPDATE),
            Self::OpenAccessFailureDetectionEventNotifier
            | Self::GetAccessFailureDetectionEvent
            | Self::IsAccessFailureDetected
            | Self::ResolveAccessFailure
            | Self::AbandonAccessFailure => bits!(ACCESS_FAILURE_RESOLUTION),
            Self::GetSaveDataCommitId => bits!(SAVE_DATA_BACK_UP | SAVE_DATA_TRANSFER_VERSION2),
            Self::SetSdCardAccessibility => bits!(SD_CARD),
            Self::SimulateDevice => bits!(DEBUG),
            Self::RegisterProgramIndexMapInfo => bits!(REGISTER_PROGRAM_INDEX_MAP_INFO),
            Self::CreateOwnSaveData
            | Self::DeleteOwnSaveData
            | Self::ReadOwnSaveDataFileSystemExtraData
            | Self::ExtendOwnSaveData
            | Self::OpenOwnSaveDataTransferProhibiter
            | Self::FindOwnSaveDataWithFilter => bits!(CREATE_OWN_SAVE_DATA),
        }
    }
}
