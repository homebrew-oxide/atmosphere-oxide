// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Checks which commands the platform sends to the file system service.

#[path = "../../ams-fssrv-adapters/tests/common/mod.rs"]
mod server;

use std::sync::{Arc, Mutex};

use ams_fs::*;
use ams_fs_client::initialize_with_session;
use ams_fssrv_adapters::{FileSystemInterfaceAdapter, FileSystemObjectPools};
use ams_fssrv_sf::{IFileSystem, Path as EncodedPath};
use ams_ncm::{Platform, RemotePlatform, StoragePlatform, SystemSaveDataInfo};
use ams_ncm_types::ProgramId;
use ams_os::set_target_firmware;
use ams_results::{Result, fs};
use ams_sf::{
    ClientProcessId, InBuffer, InStruct, Object, ObjectPool, OutBuffer, TargetFirmware, interface,
};
use ams_svc_user::simulation;
use bytemuck::{Zeroable, bytes_of};
use server::{RunningServer, Tree};

interface! {
    /// The commands of `fsp-srv` that the platform needs.
    trait IProxy(0) => ProxyClient {
        [1] fn set_current_process(&self, client: ClientProcessId) -> Result;
        [10, V16_0_0..] fn open_file_system_with_id(
            &self,
            path: InStruct<'_, EncodedPath>,
            attributes: ContentAttributes,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IFileSystem>>;
        [11] fn open_bis_file_system(&self, path: InStruct<'_, EncodedPath>, id: BisPartitionId)
            -> Result<Object<dyn IFileSystem>>;
        [23] fn create_save_data(
            &self,
            attribute: SaveDataAttribute,
            info: SaveDataCreationInfo,
        ) -> Result;
        [25] fn delete_save_data(&self, space_id: SaveDataSpaceId, id: SaveDataId) -> Result;
        [31] fn open_game_card_file_system(
            &self,
            handle: GameCardHandle,
            partition: GameCardPartition,
        ) -> Result<Object<dyn IFileSystem>>;
        [52] fn open_save_data(&self, space_id: SaveDataSpaceId, attribute: SaveDataAttribute)
            -> Result<Object<dyn IFileSystem>>;
        [57] fn read_extra_data_in_space(
            &self,
            data: OutBuffer<'_>,
            space_id: SaveDataSpaceId,
            id: SaveDataId,
        ) -> Result;
        [58] fn read_extra_data(&self, data: OutBuffer<'_>, id: SaveDataId) -> Result;
        [59] fn write_extra_data(
            &self,
            id: SaveDataId,
            space_id: SaveDataSpaceId,
            data: InBuffer<'_>,
        ) -> Result;
        [110] fn open_content_storage(&self, id: ContentStorageId)
            -> Result<Object<dyn IFileSystem>>;
        [400] fn open_device_operator(&self) -> Result<Object<dyn IDevices>>;
        [609, ..=V2_3_0] fn rights_id(&self, path: InStruct<'_, EncodedPath>) -> Result<RightsId>;
        [610, V16_0_0..] fn rights_id_and_key_generation(
            &self,
            path: InStruct<'_, EncodedPath>,
            attributes: ContentAttributes,
        ) -> Result<(RightsId, u8)>;
        [618] fn program_id(
            &self,
            path: InStruct<'_, EncodedPath>,
            attributes: ContentAttributes,
        ) -> Result<ProgramId>;
        [640] fn is_signed_partition(&self) -> Result<bool>;
        [1003] fn disable_auto_save_data_creation(&self) -> Result;
    }
}

interface! {
    trait IDevices(1) => DevicesClient {
        [202] fn game_card_handle(&self) -> Result<GameCardHandle>;
    }
}

static POOLS: FileSystemObjectPools<4, 1> = FileSystemObjectPools::new();
static FILE_SYSTEMS: ObjectPool<FileSystemInterfaceAdapter, 4> = ObjectPool::new();
static REQUESTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Writes all requests down. The save data has no flags.
struct Proxy;

static PROXY: Proxy = Proxy;

fn remember(request: String) {
    REQUESTS.lock().unwrap().push(request);
}

fn open(request: String) -> Result<Object<dyn IFileSystem>> {
    remember(request);
    let files = Tree::new();
    files.create_file(Path::from_static("/file"), 4, CreateOption::empty())?;
    let adapter = FileSystemInterfaceAdapter::new(Arc::new(files), &POOLS);
    let file_system = FILE_SYSTEMS.insert(adapter);
    file_system.ok_or(fs::ALLOCATION_MEMORY_FAILED.into())
}

fn text(path: &InStruct<'_, EncodedPath>) -> String {
    String::from_utf8(path.read().as_bytes().to_vec()).unwrap()
}

fn is_system_save_data(attribute: SaveDataAttribute) -> bool {
    let id = attribute.system_save_data_id;
    attribute
        == SaveDataAttribute::new(
            ProgramId::INVALID,
            SaveDataType::SYSTEM,
            UserId::INVALID,
            id,
        )
}

impl IDevices for Proxy {
    fn game_card_handle(&self) -> Result<GameCardHandle> {
        Ok(GameCardHandle(0x1F))
    }
}

impl IProxy for Proxy {
    fn set_current_process(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn open_file_system_with_id(
        &self,
        path: InStruct<'_, EncodedPath>,
        attributes: ContentAttributes,
        program_id: ProgramId,
        fs_type: FileSystemProxyType,
    ) -> Result<Object<dyn IFileSystem>> {
        let (attributes, program_id) = (attributes.bits(), program_id.0);
        open(format!(
            "content {} {attributes} {program_id} {}",
            text(&path),
            fs_type.0
        ))
    }

    fn open_bis_file_system(
        &self,
        path: InStruct<'_, EncodedPath>,
        id: BisPartitionId,
    ) -> Result<Object<dyn IFileSystem>> {
        open(format!("partition '{}' {}", text(&path), id.0))
    }

    fn create_save_data(&self, attribute: SaveDataAttribute, info: SaveDataCreationInfo) -> Result {
        assert!(is_system_save_data(attribute));
        let flags = SaveDataFlags::KEEP_AFTER_REFURBISHMENT;
        assert_eq!(
            info,
            SaveDataCreationInfo::new(0x6_c000, 0x6_c000, 0, flags, info.space_id)
        );
        remember(format!(
            "create {} {}",
            attribute.system_save_data_id, info.space_id.0
        ));
        Ok(())
    }

    fn delete_save_data(&self, space_id: SaveDataSpaceId, id: SaveDataId) -> Result {
        remember(format!("delete {} {id}", space_id.0));
        Ok(())
    }

    fn open_game_card_file_system(
        &self,
        handle: GameCardHandle,
        partition: GameCardPartition,
    ) -> Result<Object<dyn IFileSystem>> {
        open(format!("game card {} {}", handle.0, partition.0))
    }

    fn open_save_data(
        &self,
        space_id: SaveDataSpaceId,
        attribute: SaveDataAttribute,
    ) -> Result<Object<dyn IFileSystem>> {
        assert!(is_system_save_data(attribute));
        open(format!(
            "save data {} {}",
            space_id.0, attribute.system_save_data_id
        ))
    }

    fn read_extra_data_in_space(
        &self,
        mut data: OutBuffer<'_>,
        space_id: SaveDataSpaceId,
        id: SaveDataId,
    ) -> Result {
        let mut extra_data = SaveDataExtraData::zeroed();
        extra_data.owner_id = 5;
        data.copy_from(bytes_of(&extra_data));
        remember(format!("read {} {id}", space_id.0));
        Ok(())
    }

    fn read_extra_data(&self, data: OutBuffer<'_>, id: SaveDataId) -> Result {
        self.read_extra_data_in_space(data, SaveDataSpaceId(0xFF), id)
    }

    fn write_extra_data(
        &self,
        id: SaveDataId,
        space_id: SaveDataSpaceId,
        data: InBuffer<'_>,
    ) -> Result {
        let data: SaveDataExtraData = data.read(0).unwrap();
        // Everything else stays the same.
        assert_eq!(data.owner_id, 5);
        remember(format!("write {id} {} {}", space_id.0, data.flags.bits()));
        Ok(())
    }

    /// The first request comes too early.
    fn open_content_storage(&self, id: ContentStorageId) -> Result<Object<dyn IFileSystem>> {
        let request = format!("contents {}", id.0);
        if REQUESTS.lock().unwrap().contains(&request) {
            return open(request);
        }
        remember(request);
        Err(fs::SYSTEM_PARTITION_NOT_READY)
    }

    fn open_device_operator(&self) -> Result<Object<dyn IDevices>> {
        Ok(Object::from_static(&PROXY))
    }

    fn rights_id(&self, path: InStruct<'_, EncodedPath>) -> Result<RightsId> {
        remember(format!("rights ID {}", text(&path)));
        Ok(RightsId([1; 16]))
    }

    fn rights_id_and_key_generation(
        &self,
        path: InStruct<'_, EncodedPath>,
        attributes: ContentAttributes,
    ) -> Result<(RightsId, u8)> {
        remember(format!("rights ID {} {}", text(&path), attributes.bits()));
        Ok((RightsId([2; 16]), 3))
    }

    fn program_id(
        &self,
        path: InStruct<'_, EncodedPath>,
        attributes: ContentAttributes,
    ) -> Result<ProgramId> {
        remember(format!("program ID {} {}", text(&path), attributes.bits()));
        Ok(ProgramId(4))
    }

    fn is_signed_partition(&self) -> Result<bool> {
        remember("signed".into());
        Ok(true)
    }

    fn disable_auto_save_data_creation(&self) -> Result {
        remember("disable".into());
        Ok(())
    }
}

#[track_caller]
fn assert_requests(expected: &[&str]) {
    let requests = std::mem::take(&mut *REQUESTS.lock().unwrap());
    assert_eq!(requests, expected);
}

fn assert_has_file(file_system: &dyn FileSystem) {
    let path = Path::from_static("/file");
    let file = file_system.open_file(path, OpenMode::READ).unwrap();
    assert_eq!(file.size(), Ok(4));
}

fn check_storages(platform: &RemotePlatform) {
    let root = platform
        .open_content_storage(ContentStorageId::SD_CARD)
        .unwrap();
    assert_has_file(&root.file_system().unwrap());
    assert!(format!("{root:?}").contains("@SdCardContent:/"));
    let error = platform
        .open_content_storage(ContentStorageId::SYSTEM_0)
        .err();
    assert_eq!(error, Some(fs::INVALID_ARGUMENT.into()));
    assert_requests(&["contents 2", "contents 2"]);

    let root = platform.open_game_card().unwrap();
    assert_has_file(&root.file_system().unwrap());
    assert!(format!("{root:?}").contains("@GcS0000001f:/"));
    assert_requests(&["game card 31 2"]);

    let partition = platform.open_partition(BisPartitionId::SYSTEM).unwrap();
    assert_has_file(&partition);
    assert_requests(&["partition '' 31"]);
    assert!(platform.is_signed_partition(&partition));
    assert_requests(&[]);
    set_target_firmware(TargetFirmware::V7_0_1);
    assert!(platform.is_signed_partition(&partition));
    assert_requests(&["signed"]);
}

fn check_save_data(platform: &RemotePlatform) {
    let info = SystemSaveDataInfo {
        id: 0x120,
        space_id: SaveDataSpaceId::SD_SYSTEM,
        size: 0x6_c000,
        flags: SaveDataFlags::KEEP_AFTER_RESETTING_SYSTEM_SAVE_DATA,
    };
    platform.disable_auto_save_data_creation();
    let flags = SaveDataFlags::KEEP_AFTER_REFURBISHMENT;
    platform.create_save_data(&info, flags).unwrap();
    assert_has_file(&platform.open_save_data(&info).unwrap());
    platform.ensure_save_data_flags(&info).unwrap();
    platform.delete_save_data(&info).unwrap();
    assert_requests(&[
        "disable",
        "create 288 2",
        "save data 2 288",
        "read 255 288",
        "read 2 288",
        "write 288 2 1",
        "delete 2 288",
    ]);
    // Nothing changes if the flags are there already.
    let flags = SaveDataFlags::empty();
    let info = SystemSaveDataInfo { flags, ..info };
    platform.ensure_save_data_flags(&info).unwrap();
    assert_requests(&["read 255 288"]);
}

fn check_contents(platform: &RemotePlatform) {
    let path = ams_ncm::Path::from_static("@SystemContent:/a.nca");
    let attributes = ContentAttributes::ALL;
    assert_has_file(&platform.open_content_meta(&path, attributes).unwrap());
    let rights_id = platform.rights_id(&path, attributes).unwrap();
    assert_eq!(
        (rights_id.id, rights_id.key_generation),
        (RightsId([2; 16]), 3)
    );
    assert_eq!(platform.program_id(&path, attributes), Ok(ProgramId(4)));
    assert_requests(&[
        "content @SystemContent:/a.nca 15 0 5",
        "rights ID @SystemContent:/a.nca 15",
        "program ID @SystemContent:/a.nca 15",
    ]);

    set_target_firmware(TargetFirmware::V2_0_0);
    let rights_id = platform.rights_id(&path, attributes).unwrap();
    assert_eq!(
        (rights_id.id, rights_id.key_generation),
        (RightsId([1; 16]), 0)
    );
    assert_requests(&["rights ID @SystemContent:/a.nca"]);
}

#[test]
fn the_platform_uses_the_file_system_service() {
    simulation::run(|| {
        let server = RunningServer::start();
        let proxy = Object::<dyn IProxy>::from_static(&PROXY);
        let session = server.manager.connect(proxy);
        initialize_with_session(session.unwrap(), 1).unwrap();
        ams_fs_client::set_enabled_auto_abort(false);

        let platform = RemotePlatform::new(true);
        assert!(platform.is_development());
        for check in [check_storages, check_save_data, check_contents] {
            set_target_firmware(TargetFirmware::V17_0_0);
            check(&platform);
        }
        assert!(FILE_SYSTEMS.is_empty());
    });
}
