// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Checks which commands the mount functions send. The version of the system is the same for the
//! whole program, so this is one test in its own file.

mod common;

use std::sync::{Arc, Mutex};

use ams_fs::*;
use ams_fs_client::*;
use ams_fssrv_adapters::{FileSystemInterfaceAdapter, FileSystemObjectPools};
use ams_fssrv_sf::{IFileSystem, IStorage, Path as EncodedPath};
use ams_ncm_types::{ApplicationId, DataId, ProgramId, StorageId};
use ams_results::{Result, fs, ncm};
use ams_sf::{ClientProcessId, InStruct, Object, ObjectPool, TargetFirmware, interface};
use ams_svc_user::simulation;
use common::{RunningServer, Tree, assert_aborts, shared};

interface! {
    /// The commands of `fsp-srv` that the test needs.
    trait IProxy(0) => ProxyClient {
        [0, ..=V1_0_0] fn open_file_system(
            &self,
            path: InStruct<'_, EncodedPath>,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IFileSystem>>;
        [1] fn set_current_process(&self, client: ClientProcessId) -> Result;
        [8, V2_0_0..=V15_0_1] fn open_file_system_with_id_obsolete(
            &self,
            path: InStruct<'_, EncodedPath>,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IFileSystem>>;
        [10, V16_0_0..] fn open_file_system_with_id(
            &self,
            path: InStruct<'_, EncodedPath>,
            attributes: ContentAttributes,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IFileSystem>>;
        [11] fn open_bis_file_system(&self, path: InStruct<'_, EncodedPath>, id: BisPartitionId)
            -> Result<Object<dyn IFileSystem>>;
        [17] fn open_host_file_system(&self, path: InStruct<'_, EncodedPath>)
            -> Result<Object<dyn IFileSystem>>;
        [18] fn open_sd_card_file_system(&self) -> Result<Object<dyn IFileSystem>>;
        [31] fn open_game_card_file_system(
            &self,
            handle: GameCardHandle,
            partition: GameCardPartition,
        ) -> Result<Object<dyn IFileSystem>>;
        [36, V9_0_0..] fn open_host_file_system_with_option(
            &self,
            path: InStruct<'_, EncodedPath>,
            option: MountHostOption,
        ) -> Result<Object<dyn IFileSystem>>;
        [51] fn open_save_data_file_system(
            &self,
            space_id: SaveDataSpaceId,
            attribute: SaveDataAttribute,
        ) -> Result<Object<dyn IFileSystem>>;
        [52] fn open_save_data_file_system_by_system_save_data_id(
            &self,
            space_id: SaveDataSpaceId,
            attribute: SaveDataAttribute,
        ) -> Result<Object<dyn IFileSystem>>;
        [110] fn open_content_storage_file_system(&self, id: ContentStorageId)
            -> Result<Object<dyn IFileSystem>>;
        [202] fn open_data_storage_by_data_id(&self, data_id: DataId, storage_id: StorageId)
            -> Result<Object<dyn IStorage>>;
        [609, V2_0_0..=V15_0_1] fn rights_id_by_path(&self, path: InStruct<'_, EncodedPath>)
            -> Result<RightsId>;
        [610, V3_0_0..=V15_0_1] fn rights_id_and_key_generation_by_path_obsolete(
            &self,
            path: InStruct<'_, EncodedPath>,
        ) -> Result<(RightsId, u8)>;
        [610, V16_0_0..] fn rights_id_and_key_generation_by_path(
            &self,
            path: InStruct<'_, EncodedPath>,
            attributes: ContentAttributes,
        ) -> Result<(RightsId, u8)>;
    }
}

static POOLS: FileSystemObjectPools<8, 1> = FileSystemObjectPools::new();
static FILE_SYSTEMS: ObjectPool<FileSystemInterfaceAdapter, 16> = ObjectPool::new();
static REQUESTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Writes all requests down.
struct Proxy;

fn remember(request: String) {
    REQUESTS.lock().unwrap().push(request);
}

fn open(request: String) -> Result<Object<dyn IFileSystem>> {
    remember(request);
    let adapter = FileSystemInterfaceAdapter::new(Arc::new(Tree::new()), &POOLS);
    FILE_SYSTEMS
        .insert(adapter)
        .ok_or(fs::ALLOCATION_MEMORY_FAILED.into())
}

fn text(path: &InStruct<'_, EncodedPath>) -> String {
    String::from_utf8(path.read().as_bytes().to_vec()).unwrap()
}

fn save_data(space_id: SaveDataSpaceId, attribute: SaveDataAttribute) -> String {
    format!(
        "{} {} {:#x} {:#x} {:?}",
        space_id.0,
        attribute.save_data_type.0,
        attribute.program_id.0,
        attribute.system_save_data_id,
        attribute.user_id.0,
    )
}

impl IProxy for Proxy {
    fn open_file_system(
        &self,
        path: InStruct<'_, EncodedPath>,
        fs_type: FileSystemProxyType,
    ) -> Result<Object<dyn IFileSystem>> {
        open(format!("0 {} {}", text(&path), fs_type.0))
    }

    fn set_current_process(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn open_file_system_with_id_obsolete(
        &self,
        path: InStruct<'_, EncodedPath>,
        program_id: ProgramId,
        fs_type: FileSystemProxyType,
    ) -> Result<Object<dyn IFileSystem>> {
        open(format!("8 {} {} {}", text(&path), program_id.0, fs_type.0))
    }

    fn open_file_system_with_id(
        &self,
        path: InStruct<'_, EncodedPath>,
        attributes: ContentAttributes,
        program_id: ProgramId,
        fs_type: FileSystemProxyType,
    ) -> Result<Object<dyn IFileSystem>> {
        let path = text(&path);
        let (attributes, program_id) = (attributes.bits(), program_id.0);
        open(format!("10 {path} {attributes} {program_id} {}", fs_type.0))
    }

    fn open_bis_file_system(
        &self,
        path: InStruct<'_, EncodedPath>,
        id: BisPartitionId,
    ) -> Result<Object<dyn IFileSystem>> {
        open(format!("11 '{}' {}", text(&path), id.0))
    }

    fn open_host_file_system(
        &self,
        path: InStruct<'_, EncodedPath>,
    ) -> Result<Object<dyn IFileSystem>> {
        open(format!("17 '{}'", text(&path)))
    }

    fn open_sd_card_file_system(&self) -> Result<Object<dyn IFileSystem>> {
        open("18".into())
    }

    fn open_game_card_file_system(
        &self,
        handle: GameCardHandle,
        partition: GameCardPartition,
    ) -> Result<Object<dyn IFileSystem>> {
        open(format!("31 {} {}", handle.0, partition.0))
    }

    fn open_host_file_system_with_option(
        &self,
        path: InStruct<'_, EncodedPath>,
        option: MountHostOption,
    ) -> Result<Object<dyn IFileSystem>> {
        open(format!("36 '{}' {}", text(&path), option.bits()))
    }

    fn open_save_data_file_system(
        &self,
        space_id: SaveDataSpaceId,
        attribute: SaveDataAttribute,
    ) -> Result<Object<dyn IFileSystem>> {
        open(format!("51 {}", save_data(space_id, attribute)))
    }

    fn open_save_data_file_system_by_system_save_data_id(
        &self,
        space_id: SaveDataSpaceId,
        attribute: SaveDataAttribute,
    ) -> Result<Object<dyn IFileSystem>> {
        open(format!("52 {}", save_data(space_id, attribute)))
    }

    /// The first request comes too early.
    fn open_content_storage_file_system(
        &self,
        id: ContentStorageId,
    ) -> Result<Object<dyn IFileSystem>> {
        let request = format!("110 {}", id.0);
        if REQUESTS.lock().unwrap().contains(&request) {
            return open(request);
        }
        remember(request);
        Err(fs::SYSTEM_PARTITION_NOT_READY)
    }

    fn open_data_storage_by_data_id(
        &self,
        data_id: DataId,
        storage_id: StorageId,
    ) -> Result<Object<dyn IStorage>> {
        remember(format!("202 {} {}", data_id.0, storage_id.0));
        Err(ncm::CONTENT_META_NOT_FOUND)
    }

    fn rights_id_by_path(&self, path: InStruct<'_, EncodedPath>) -> Result<RightsId> {
        remember(format!("609 {}", text(&path)));
        Ok(RightsId::default())
    }

    fn rights_id_and_key_generation_by_path_obsolete(
        &self,
        path: InStruct<'_, EncodedPath>,
    ) -> Result<(RightsId, u8)> {
        remember(format!("610 {}", text(&path)));
        Ok((RightsId::default(), 4))
    }

    fn rights_id_and_key_generation_by_path(
        &self,
        path: InStruct<'_, EncodedPath>,
        attributes: ContentAttributes,
    ) -> Result<(RightsId, u8)> {
        remember(format!("610 {} {}", text(&path), attributes.bits()));
        Ok((RightsId::default(), 5))
    }
}

#[track_caller]
fn assert_requests(expected: &[&str]) {
    let requests = std::mem::take(&mut *REQUESTS.lock().unwrap());
    assert_eq!(requests, expected);
}

#[track_caller]
fn assert_common_path(path: &str, expected: &str) {
    let mut buffer = [0; 0x40];
    let length = convert_to_fs_common_path(&mut buffer, path).unwrap();
    assert_eq!(str::from_utf8(&buffer[..length]), Ok(expected));
}

fn check_partitions_and_cards() {
    mount_bis("bis", BisPartitionId::USER).unwrap();
    mount_bis(BIS_SYSTEM_PARTITION_MOUNT_NAME, BisPartitionId::SYSTEM).unwrap();
    mount_sd_card("sdmc").unwrap();
    let handle = GameCardHandle(0x1F);
    mount_game_card_partition("card", handle, GameCardPartition::SECURE).unwrap();
    assert_requests(&["11 '' 30", "11 '' 31", "18", "31 31 2"]);

    assert_common_path("bis:/a", "@User:/a");
    assert_common_path("@System:/a", "@System:/a");
    assert_common_path("sdmc:/a", "@Sdcard:/a");
    assert_common_path("card:/a", "@GcS0000001f:/a");
    for name in ["bis", "@System", "sdmc", "card"] {
        create_file(format!("{name}:/a"), 0, CreateOption::empty()).unwrap();
        assert_eq!(delete_file(format!("{name}:/a")), Ok(()));
    }
    // The query gives a number that is not zero for every path.
    assert!(is_signed_system_partition_on_sd_card_valid("@System:/"));
    assert_eq!(mount_sd_card("sdmc"), Err(fs::MOUNT_NAME_ALREADY_EXISTS));
    assert_requests(&["18"]);
    assert_eq!(mount_sd_card("a"), Err(fs::INVALID_MOUNT_NAME));
    assert_eq!(mount_sd_card("a/b"), Err(fs::INVALID_MOUNT_NAME));
    assert_requests(&[]);

    for name in ["bis", "@System", "sdmc", "card"] {
        unmount(name);
    }
    assert!(FILE_SYSTEMS.is_empty());
}

fn check_contents() {
    let name = content_storage_mount_name(ContentStorageId::USER);
    mount_content_storage(name, ContentStorageId::USER).unwrap();
    assert_requests(&["110 1", "110 1"]);
    assert_common_path("@UserContent:/a", "@UserContent:/a");
    unmount(name);

    let error = open_data_storage(DataId(3), StorageId::BUILT_IN_SYSTEM).unwrap_err();
    assert_eq!(error, fs::TARGET_NOT_FOUND);
    assert_requests(&["202 3 3"]);

    let attributes = ContentAttributes::empty();
    let path = "@User:/a.nca";
    assert_eq!(
        mount_content("content", path, attributes, ContentType::DATA),
        Err(fs::INVALID_ARGUMENT.into())
    );
    // Reserved names are only for some functions.
    assert_eq!(
        mount_application_package("@package", path),
        Err(fs::INVALID_MOUNT_NAME)
    );
    assert_requests(&[]);
}

fn check_content_in_version(version: TargetFirmware, expected: &[&str]) {
    ams_os::set_target_firmware(version);
    let attributes = ContentAttributes::ALL;
    let path = "@User:/a.nca";
    mount_content("meta", path, attributes, ContentType::META).unwrap();
    let id = ProgramId(5);
    mount_content_of_program("control", path, attributes, id, ContentType::CONTROL).unwrap();
    mount_application_package("package", "@Sdcard:/a.nsp").unwrap();
    for name in ["meta", "control", "package"] {
        unmount(name);
    }
    assert_requests(expected);
}

fn check_save_data() {
    let user = UserId([1, 2]);
    mount_system_save_data("save", SaveDataSpaceId::SYSTEM, 0x8000_0000_0000_0010, user).unwrap();
    mount_device_save_data("device").unwrap();
    mount_device_save_data_of_application("application", ApplicationId(6)).unwrap();
    for name in ["save", "device", "application"] {
        unmount(name);
    }
    assert_requests(&[
        "52 0 0 0x0 0x8000000000000010 [1, 2]",
        "51 1 3 0x0 0x0 [0, 0]",
        "51 1 3 0x6 0x0 [0, 0]",
    ]);
}

fn check_computer() {
    let option = MountHostOption::PSEUDO_CASE_SENSITIVE;
    mount_host("host", "C:/dir", MountHostOption::empty()).unwrap();
    mount_host("here", "", option).unwrap();
    mount_host_root(option).unwrap();
    assert_requests(&["17 'C:/dir'", "36 '.' 1", "36 '' 1"]);
    assert_common_path("host:/a", "@Host:C:/dir/a");
    assert_common_path("C:/a", "@Host:C:/a");

    // Paths of the computer do not need a name.
    assert_eq!(entry_type("host:/a"), Err(fs::PATH_NOT_FOUND));
    unmount("host");
    unmount("here");
    unmount_host_root();
    assert_eq!(entry_type("C:/a"), Err(fs::NOT_MOUNTED));
}

fn check_rights_id_in_version(version: TargetFirmware, expected: &str) {
    ams_os::set_target_firmware(version);
    rights_id("@User:/a.nca", ContentAttributes::ALL).unwrap();
    assert_requests(&[expected]);
}

#[test]
fn mount_functions_send_the_command_of_the_version() {
    simulation::run(|| {
        ams_os::set_target_firmware(TargetFirmware::V10_0_0);
        set_enabled_auto_abort(false);
        let server = RunningServer::start();
        let object = Object::<dyn IProxy>::from_static(shared(Proxy));
        let session = server.manager.connect(object).unwrap();
        initialize_with_session(session, 1).unwrap();

        check_partitions_and_cards();
        check_contents();
        check_save_data();
        check_computer();
        assert_aborts(fs::NOT_MOUNTED, || {
            is_signed_system_partition_on_sd_card_valid("nothing:/")
        });

        check_content_in_version(
            TargetFirmware::V1_0_0,
            &["0 @User:/a.nca 5", "0 @User:/a.nca 3", "0 @Sdcard:/a.nsp 7"],
        );
        check_content_in_version(
            TargetFirmware::V15_0_1,
            &[
                "8 @User:/a.nca 0 5",
                "8 @User:/a.nca 5 3",
                "8 @Sdcard:/a.nsp 0 7",
            ],
        );
        check_content_in_version(
            TargetFirmware::V16_0_0,
            &[
                "10 @User:/a.nca 15 0 5",
                "10 @User:/a.nca 15 5 3",
                "10 @Sdcard:/a.nsp 0 0 7",
            ],
        );
        check_rights_id_in_version(TargetFirmware::V2_0_0, "609 @User:/a.nca");
        check_rights_id_in_version(TargetFirmware::V3_0_0, "610 @User:/a.nca");
        check_rights_id_in_version(TargetFirmware::V16_0_0, "610 @User:/a.nca 15");
    });
}
