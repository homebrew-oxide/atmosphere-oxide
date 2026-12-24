// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Mounts data of the system from a RomFS image behind the service.

mod common;
#[path = "../../ams-fs/tests/common/mod.rs"]
mod images;

use std::sync::{Arc, Mutex};

use ams_fs::*;
use ams_fs_client::*;
use ams_fssrv_adapters::StorageInterfaceAdapter;
use ams_fssrv_sf::IStorage;
use ams_ncm_types::{DataId, StorageId, SystemDataId};
use ams_results::{Result, fs, ncm};
use ams_sf::{ClientProcessId, InBuffer, Object, ObjectPool, interface};
use ams_svc_user::simulation;
use common::{RunningServer, shared};
use images::rom_fs_image;

interface! {
    /// The commands of `fsp-srv` that the test needs.
    trait IProxy(0) => ProxyClient {
        [1] fn set_current_process(&self, client: ClientProcessId) -> Result;
        [202] fn open_data_storage_by_data_id(&self, data_id: DataId, storage_id: StorageId)
            -> Result<Object<dyn IStorage>>;
        [1005] fn global_access_log_mode(&self) -> Result<AccessLogMode>;
        [1006] fn output_access_log_to_sd_card(&self, buffer: InBuffer<'_>) -> Result;
        [1011] fn program_index_for_access_log(&self) -> Result<(u32, u32)>;
    }
}

static STORAGES: ObjectPool<StorageInterfaceAdapter, 2> = ObjectPool::new();
static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Proxy;

impl IProxy for Proxy {
    fn set_current_process(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn open_data_storage_by_data_id(
        &self,
        data_id: DataId,
        storage_id: StorageId,
    ) -> Result<Object<dyn IStorage>> {
        if data_id != SystemDataId::SYSTEM_VERSION.into()
            || storage_id != StorageId::BUILT_IN_SYSTEM
        {
            return Err(ncm::CONTENT_META_NOT_FOUND);
        }
        let image = rom_fs_image(&["/a"], &[("/file", b"version"), ("/a/b", b"b")]);
        let adapter = StorageInterfaceAdapter::new(Arc::new(MemoryStorage::new(image)));
        STORAGES
            .insert(adapter)
            .ok_or(fs::ALLOCATION_MEMORY_FAILED.into())
    }

    fn global_access_log_mode(&self) -> Result<AccessLogMode> {
        Ok(AccessLogMode::SD_CARD)
    }

    fn output_access_log_to_sd_card(&self, buffer: InBuffer<'_>) -> Result {
        let mut line = vec![0; buffer.len()];
        buffer.copy_to(&mut line);
        let line = String::from_utf8(line).unwrap();
        if let Some((_, function)) = line.split_once("function: ") {
            LINES.lock().unwrap().push(function.into());
        }
        Ok(())
    }

    fn program_index_for_access_log(&self) -> Result<(u32, u32)> {
        Ok((0, 1))
    }
}

fn check_files() {
    let file = open_file("system:/file", OpenMode::READ).unwrap();
    let mut buffer = [0; 7];
    file.read_exact(0, &mut buffer).unwrap();
    assert_eq!(&buffer, b"version");
    assert_eq!(entry_type("system:/a"), Ok(DirectoryEntryType::DIRECTORY));
    drop(file);
    unmount("system");
    assert!(STORAGES.is_empty());
}

#[test]
fn system_data_can_be_mounted() {
    simulation::run(|| {
        set_enabled_auto_abort(false);
        let server = RunningServer::start();
        let object = Object::<dyn IProxy>::from_static(shared(Proxy));
        let session = server.manager.connect(object).unwrap();
        initialize_with_session(session, 1).unwrap();
        let id = SystemDataId::SYSTEM_VERSION;

        mount_system_data("system", id).unwrap();
        check_files();
        let size = query_mount_system_data_cache_size(id).unwrap();
        mount_system_data_with_cache("system", id, vec![0; size]).unwrap();
        check_files();

        let small = mount_system_data_with_cache("system", id, vec![0; size - 1]);
        assert_eq!(small, Err(fs::PRECONDITION_VIOLATION.into()));
        assert_eq!(
            mount_system_data("@system", id),
            Err(fs::INVALID_MOUNT_NAME)
        );
        assert_eq!(
            mount_data("system", id.into(), StorageId::SD_CARD),
            Err(fs::TARGET_NOT_FOUND)
        );
        assert_eq!(entry_type("system:/a"), Err(fs::NOT_MOUNTED));
        assert!(STORAGES.is_empty());

        set_local_system_access_log_for_debug(true);
        query_mount_system_data_cache_size(id).unwrap();
        mount_system_data("system", id).unwrap();
        unmount("system");
        assert_eq!(
            *LINES.lock().unwrap(),
            [
                format!(
                    "\"QueryMountSystemDataCacheSize\", systemdataid: 0x100000000000809, \
                     read_size: {size} }}\n"
                ),
                "\"MountSystemData\", name: \"system\", systemdataid: 0x100000000000809 }\n".into(),
                "\"Unmount\", name: \"system\" }\n".into(),
            ]
        );
    });
}
