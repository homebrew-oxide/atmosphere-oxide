// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Opens the save data and the directory for reports with a service that has them in memory.

use std::fmt::Write;
use std::sync::{Arc, Mutex};

use ams_erpt::{Storages, SystemStorages};
use ams_fs::{
    CreateOption, Path, SaveDataAttribute, SaveDataCreationInfo, SaveDataExtraData,
    SaveDataSpaceId, SaveDataType,
};
use ams_fs_client::initialize_with_session;
use ams_fs_mock::MockFileSystem;
use ams_fssrv_adapters::{FileSystemInterfaceAdapter, FileSystemObjectPools};
use ams_fssrv_sf::IFileSystem;
use ams_os::set_target_firmware;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{Result, fs};
use ams_sf::{
    ClientProcessId, Object, ObjectPool, OutBuffer, ServerManager, TargetFirmware, interface,
};
use ams_svc_user::simulation;
use ams_util::{KIB, MIB};
use bytemuck::{Zeroable, bytes_of};

const ID: u64 = 0x8000_0000_0000_00D1;

interface! {
    /// The commands of `fsp-srv` that the test needs.
    trait IProxy(0) => ProxyClient {
        [1] fn set_current_process(&self, client: ClientProcessId) -> Result;
        [18] fn open_sd_card_file_system(&self) -> Result<Object<dyn IFileSystem>>;
        [23] fn create_save_data(
            &self,
            attribute: SaveDataAttribute,
            creation_info: SaveDataCreationInfo,
        ) -> Result;
        [28] fn delete_save_data(
            &self,
            space_id: SaveDataSpaceId,
            attribute: SaveDataAttribute,
        ) -> Result;
        [32] fn extend_save_data(
            &self,
            space_id: SaveDataSpaceId,
            id: u64,
            size: i64,
            journal_size: i64,
        ) -> Result;
        [52] fn open_save_data(
            &self,
            space_id: SaveDataSpaceId,
            attribute: SaveDataAttribute,
        ) -> Result<Object<dyn IFileSystem>>;
        [58] fn read_extra_data(&self, buffer: OutBuffer<'_>, id: u64) -> Result;
        [1003] fn disable_auto_save_data_creation(&self) -> Result;
    }
}

static POOLS: FileSystemObjectPools<8, 1> = FileSystemObjectPools::new();
static FILE_SYSTEMS: ObjectPool<FileSystemInterfaceAdapter, 4> = ObjectPool::new();

#[derive(Default)]
struct Proxy {
    sd_card: Arc<MockFileSystem>,
    /// The size of the save data and of the journal, if there are any.
    save_data: Mutex<Option<(i64, i64)>>,
    requests: Mutex<String>,
}

impl Proxy {
    fn log(&self, request: &str) {
        writeln!(self.requests.lock().unwrap(), "{request}").unwrap();
    }

    fn take_requests(&self) -> String {
        std::mem::take(&mut self.requests.lock().unwrap())
    }

    fn sizes(&self) -> Result<(i64, i64)> {
        self.save_data.lock().unwrap().ok_or(fs::TARGET_NOT_FOUND)
    }
}

fn serve(file_system: Arc<MockFileSystem>) -> Result<Object<dyn IFileSystem>> {
    let adapter = FileSystemInterfaceAdapter::new(file_system, &POOLS);
    Ok(FILE_SYSTEMS.insert(adapter).unwrap())
}

fn check(space_id: SaveDataSpaceId, attribute: SaveDataAttribute) {
    assert_eq!(space_id, SaveDataSpaceId::SYSTEM);
    assert_eq!(attribute.save_data_type, SaveDataType::SYSTEM);
    assert_eq!(attribute.system_save_data_id, ID);
}

impl IProxy for Proxy {
    fn set_current_process(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn open_sd_card_file_system(&self) -> Result<Object<dyn IFileSystem>> {
        serve(self.sd_card.clone())
    }

    fn create_save_data(&self, attribute: SaveDataAttribute, info: SaveDataCreationInfo) -> Result {
        check(info.space_id, attribute);
        self.log(&format!("create {:#x}", info.flags.bits()));
        *self.save_data.lock().unwrap() = Some((info.size, info.journal_size));
        Ok(())
    }

    fn delete_save_data(&self, space_id: SaveDataSpaceId, attribute: SaveDataAttribute) -> Result {
        check(space_id, attribute);
        self.log("delete");
        *self.save_data.lock().unwrap() = None;
        Ok(())
    }

    fn extend_save_data(
        &self,
        space_id: SaveDataSpaceId,
        id: u64,
        size: i64,
        journal_size: i64,
    ) -> Result {
        assert_eq!((space_id, id), (SaveDataSpaceId::SYSTEM, ID));
        self.log("extend");
        *self.save_data.lock().unwrap() = Some((size, journal_size));
        Ok(())
    }

    fn open_save_data(
        &self,
        space_id: SaveDataSpaceId,
        attribute: SaveDataAttribute,
    ) -> Result<Object<dyn IFileSystem>> {
        check(space_id, attribute);
        self.log("open");
        self.sizes()?;
        serve(Arc::default())
    }

    fn read_extra_data(&self, mut buffer: OutBuffer<'_>, id: u64) -> Result {
        assert_eq!(id, ID);
        let mut data = SaveDataExtraData::zeroed();
        (data.available_size, data.journal_size) = self.sizes()?;
        buffer.copy_from(bytes_of(&data));
        Ok(())
    }

    fn disable_auto_save_data_creation(&self) -> Result {
        self.log("disable");
        Ok(())
    }
}

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

#[test]
fn prepares_the_files_of_the_server() {
    simulation::run(|| {
        set_target_firmware(TargetFirmware::V20_0_0);
        let proxy = leak(Proxy::default());
        let server = leak(ServerManager::<1, 4, 0x1000, 1, 16>::new());
        let storage = leak(ThreadStorage::<0x10000>::new());
        let thread = storage.spawn(&ThreadOptions::new("fs", 16), || server.run());
        let object = Object::<dyn IProxy>::from_static(proxy);
        initialize_with_session(server.connect(object).unwrap(), 1).unwrap();
        let storages = SystemStorages;
        let open = || drop(storages.open_save_data().unwrap());

        let full_size = (11 * MIB as i64, 2720 * KIB as i64);
        open();
        assert_eq!(proxy.take_requests(), "disable\nopen\ncreate 0x4\nopen\n");
        assert_eq!(proxy.sizes(), Ok(full_size));
        open();
        assert_eq!(proxy.take_requests(), "disable\nopen\n");

        // Older versions had smaller ones.
        for size in [(MIB as i64, full_size.1), (full_size.0, KIB as i64)] {
            *proxy.save_data.lock().unwrap() = Some(size);
            open();
            assert_eq!(proxy.take_requests(), "disable\nextend\nopen\n");
            assert_eq!(proxy.sizes(), Ok(full_size));
        }
        set_target_firmware(TargetFirmware::V21_0_0);
        open();
        storages.delete_save_data().unwrap();
        assert_eq!(proxy.take_requests(), "open\ndelete\n");

        for name in ["/a", "/b"] {
            let directory = storages.open_report_directory().unwrap();
            let path = Path::from_static(name);
            directory
                .create_file(path, 3, CreateOption::empty())
                .unwrap();
        }
        for path in ["/atmosphere/erpt_reports/a", "/atmosphere/erpt_reports/b"] {
            assert_eq!(proxy.sd_card.get(path), Some(vec![0; 3]));
        }

        server.request_stop();
        thread.unwrap().join();
    });
}
