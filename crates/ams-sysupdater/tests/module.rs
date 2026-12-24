// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs the module of the program between a client and the other services.

mod common;

use std::sync::{Arc, Mutex};

use ams_fssrv::initialize_library;
use ams_fssystem::NcaKeys;
use ams_mitm_core::{initialization, run_modules, wait_initialized};
use ams_mitm_mock::{KEY_SOURCES, MockConsole};
use ams_ncm::Path;
use ams_nim::INetworkInstallManager;
use ams_os::set_target_firmware;
use ams_results::{Result, fs, ncm, ns};
use ams_settings::PlatformRegion;
use ams_sf::*;
use ams_sm::{ServiceManager, ServiceName};
use ams_sm_mock::{MockServices, spawn};
use ams_smc::ConfigItem;
use ams_spl::{AccessKey, AesKey, Fs, KeySource, Spl};
use ams_svc_user::simulation;
use ams_sysupdater::{Configuration, MODULE, SystemUpdateClient, set_up};
use common::{DownloadService, Downloads, ISettings, Settings, lend};

interface! {
    trait ISpl(0) => SplClient {
        [0] fn get_config(&self, item: u32) -> Result<u64>;
        [2] fn generate_aes_kek(&self, source: KeySource, generation: u32, option: u32)
            -> Result<AccessKey>;
        [4] fn generate_aes_key(&self, access_key: AccessKey, source: KeySource) -> Result<AesKey>;
        [11] fn is_development(&self) -> Result<bool>;
        [21] fn allocate_aes_key_slot(&self) -> Result<i32>;
        [22] fn deallocate_aes_key_slot(&self, key_slot: i32) -> Result;
    }
}

#[derive(Default)]
struct KeyService {
    next_slot: Mutex<i32>,
    /// The sources of all keys and their generations.
    keys: Mutex<Vec<(u8, u32)>>,
}

impl ISpl for KeyService {
    fn get_config(&self, item: u32) -> Result<u64> {
        assert_eq!(item, ConfigItem::IS_DEVELOPMENT_FUNCTION_ENABLED.0);
        Ok(0)
    }

    fn generate_aes_kek(&self, source: KeySource, generation: u32, _: u32) -> Result<AccessKey> {
        self.keys.lock().unwrap().push((source.0[0], generation));
        Ok(AccessKey(source.0))
    }

    fn generate_aes_key(&self, access_key: AccessKey, source: KeySource) -> Result<AesKey> {
        assert_eq!(access_key.0, [4; 0x10]);
        Ok(AesKey(source.0))
    }

    fn is_development(&self) -> Result<bool> {
        Ok(false)
    }

    fn allocate_aes_key_slot(&self) -> Result<i32> {
        let mut slot = self.next_slot.lock().unwrap();
        *slot += 1;
        Ok(*slot)
    }

    fn deallocate_aes_key_slot(&self, _: i32) -> Result {
        Ok(())
    }
}

interface! {
    trait INothing(0) => NothingClient {}
}

struct Nothing;

impl INothing for Nothing {}

const KEYS: NcaKeys = NcaKeys {
    header_sign_1_key_moduli: [[0xFF; 0x100]; 2],
    key_area_encryption_key_sources: [
        KeySource([1; 0x10]),
        KeySource([2; 0x10]),
        KeySource([3; 0x10]),
    ],
    header_encryption_key_source: KeySource([4; 0x10]),
    header_encrypted_encryption_keys: [[5; 0x10], [6; 0x10]],
};

#[test]
fn the_module_serves_clients() {
    static SERVICES: MockServices = MockServices::new();
    static SPL: ServerManager<1, 4> = ServerManager::new();
    static NCM: ServerManager<1, 4> = ServerManager::new();
    static NIM: ServerManager<1, 4, 0x100> = ServerManager::new();
    static SETTINGS: ServerManager<1, 4, 0x100> = ServerManager::new();

    let console = MockConsole::new();
    console.sd_card.add("/update/notes.txt", b"text".to_vec());
    console.sd_card.add("/broken/a.cnmt.nca", vec![0; 0x4000]);
    let console: &'static MockConsole = Box::leak(Box::new(console));
    let key_service: &'static KeyService = Box::leak(Box::default());
    let downloads = Arc::<Downloads>::default();
    downloads
        .tasks
        .lock()
        .unwrap()
        .push(bytemuck::cast([7u64; 2]));
    *downloads.error.lock().unwrap() = Some(ncm::INVALID_INSTALL_TASK_STATE);
    let downloads: &'static DownloadService = Box::leak(Box::new(DownloadService(downloads)));

    simulation::run(|| {
        set_target_firmware(TargetFirmware::V9_0_0);
        SERVICES.start();
        let name = ServiceName::new;
        let object = Object::<dyn ISpl>::from_static(key_service);
        SERVICES.serve(name("spl:fs"), &SPL, object);
        SERVICES.serve(
            name("ncm"),
            &NCM,
            Object::<dyn INothing>::from_static(&Nothing),
        );
        let nim = Object::<dyn INetworkInstallManager>::from_static(downloads);
        SERVICES.serve(name("nim"), &NIM, nim);
        let settings = Object::<dyn ISettings>::from_static(&Settings(PlatformRegion::GLOBAL));
        SERVICES.serve(name("set:sys"), &SETTINGS, settings);

        let services = ServiceManager::open().unwrap();
        let spl = Box::leak(Box::new(Spl::<Fs>::open(&services).unwrap()));
        set_up(Configuration {
            creator: initialize_library(spl, &KEYS).unwrap(),
            spl,
            custom_public_key: [0xC5; 0x100],
            is_rcm_bug_patched: false,
        });
        ams_mitm_core::set_up(console, KEY_SOURCES);
        std::mem::forget(spawn(|| run_modules(&[&MODULE])));
        initialization::start_initialize();
        wait_initialized();

        let session = services.get_service(name("ams:su")).unwrap();
        let client = SystemUpdateClient::from(Session::new(session).unwrap());
        let information = |path: &str| {
            let path = Path::new(path.as_bytes()).unwrap();
            client.get_update_information(&path).err()
        };
        let nothing = Some(ncm::SYSTEM_UPDATE_NOT_FOUND_IN_PACKAGE);
        assert_eq!(information("/update"), nothing);
        assert_eq!(information("/none"), Some(fs::PATH_NOT_FOUND));
        // The header is not one after the decryption.
        let result = information("/broken");
        assert_eq!(result, Some(fs::INVALID_NCA_SIGNATURE));
        assert_eq!(client.has_prepared_update(), Err(ns::CARD_UPDATE_NOT_SETUP));

        let memory = lend();
        let path = Path::from_static("/update");
        let result = client.setup_update(memory.handle(), memory.size() as u64, &path, false);
        assert_eq!(result, Err(ncm::INVALID_INSTALL_TASK_STATE));

        let keys = key_service.keys.lock().unwrap();
        assert!(keys.contains(&(3, 0)) && keys.contains(&(4, 0)));
    });
}
