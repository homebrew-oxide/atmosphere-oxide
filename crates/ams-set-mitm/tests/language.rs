// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Games and `ns` ask for the language and the region.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use ams_mitm_core::{initialization, run_modules, set_up};
use ams_mitm_mock::{KEY_SOURCES, MockConsole};
use ams_ncm_types::{ProgramId, SystemProgramId};
use ams_os::{Mutex, set_target_firmware};
use ams_results::pm;
use ams_set_mitm::MODULE;
use ams_settings::{LanguageCode, RegionCode};
use ams_sf::*;
use ams_sm::{MitmProcessInfo, OverrideFlags, ServiceName};
use ams_sm_mock::{MockServices, spawn};
use ams_svc_user::simulation;

interface! {
    trait IReal(0) => RealClient {
        [0] fn language_code(&self) -> Result<LanguageCode>;
        [3] fn language_count(&self) -> Result<i32>;
        [4] fn region_code(&self) -> Result<RegionCode>;
    }
}

#[derive(Default)]
struct Real {
    calls: Mutex<Vec<u32>>,
}

impl IReal for Real {
    fn language_code(&self) -> Result<LanguageCode> {
        self.calls.lock().push(0);
        Ok(LanguageCode::new("de"))
    }

    fn language_count(&self) -> Result<i32> {
        Ok(15)
    }

    fn region_code(&self) -> Result<RegionCode> {
        self.calls.lock().push(4);
        Ok(RegionCode::EUROPE)
    }
}

interface! {
    trait IDebugMonitor(0) => DebugMonitorClient {
        [4] fn application_process_id(&self) -> Result<u64>;
    }
}

interface! {
    trait IInformation(0) => InformationClient {
        [0] fn program_id(&self, process_id: u64) -> Result<ProgramId>;
    }
}

/// The process ID and the program ID are the same number.
struct Processes {
    application: AtomicU64,
}

impl IDebugMonitor for Processes {
    fn application_process_id(&self) -> Result<u64> {
        match self.application.load(Relaxed) {
            0 => Err(pm::PROCESS_NOT_FOUND),
            id => Ok(id),
        }
    }
}

impl IInformation for Processes {
    fn program_id(&self, process_id: u64) -> Result<ProgramId> {
        Ok(ProgramId(process_id))
    }
}

const JAPANESE_GAME: u64 = 0x0100_0000_0001_0000;
const BROKEN_GAME: u64 = 0x0100_0000_0002_0000;
const OTHER_GAME: u64 = 0x0100_0000_0003_0000;

#[test]
fn games_get_the_language_of_the_user() {
    static MANAGER: MockServices = MockServices::new();
    static SERVER: ServerManager<1, 0x20> = ServerManager::new();
    static MONITOR: ServerManager<1, 4> = ServerManager::new();
    static INFORMATION: ServerManager<1, 4> = ServerManager::new();
    static PROCESSES: Processes = Processes {
        application: AtomicU64::new(0),
    };
    const NAME: ServiceName = ServiceName::new("set");

    let real: &'static Real = Box::leak(Box::default());
    let calls = || std::mem::take(&mut *real.calls.lock());
    let console: &'static MockConsole = Box::leak(Box::new(MockConsole::new()));
    for (game, language, region) in [
        (JAPANESE_GAME, "ja", "JPN"),
        // Only the region is a known one.
        (BROKEN_GAME, "xx", "USA"),
    ] {
        console.sd_card.add(
            &format!("/atmosphere/contents/{}/config.ini", ProgramId(game)),
            format!("[override_config]\noverride_language={language}\noverride_region={region}"),
        );
    }

    simulation::run(|| {
        set_target_firmware(TargetFirmware::V15_0_0);
        MANAGER.start();
        MANAGER.serve(NAME, &SERVER, Object::<dyn IReal>::from_static(real));
        let monitor = Object::<dyn IDebugMonitor>::from_static(&PROCESSES);
        MANAGER.serve(ServiceName::new("pm:dmnt"), &MONITOR, monitor);
        let information = Object::<dyn IInformation>::from_static(&PROCESSES);
        MANAGER.serve(ServiceName::new("pm:info"), &INFORMATION, information);
        set_up(console, KEY_SOURCES);
        initialization::start_initialize();
        core::mem::forget(spawn(|| run_modules(&[&MODULE])));

        let connect = |program_id| {
            let client = MitmProcessInfo {
                program_id,
                ..MitmProcessInfo::default()
            };
            RealClient::from(MANAGER.connect_as(NAME, client))
        };
        let locale = |client: &RealClient<Session>| {
            let language = client.language_code().unwrap();
            let language = String::from_utf8_lossy(language.as_bytes()).into_owned();
            (language, client.region_code().unwrap())
        };
        let german = ("de".to_owned(), RegionCode::EUROPE);

        let client = connect(JAPANESE_GAME);
        assert_eq!(locale(&client), ("ja".into(), RegionCode::JAPAN));
        assert_eq!(calls(), []);
        assert_eq!(client.language_count(), Ok(15));

        // The system only has to answer once.
        let client = connect(BROKEN_GAME);
        assert_eq!(locale(&client), ("de".into(), RegionCode::AMERICA));
        assert_eq!(locale(&client), ("de".into(), RegionCode::AMERICA));
        assert_eq!(calls(), [0]);

        let client = connect(OTHER_GAME);
        assert_eq!(locale(&client), german);
        assert_eq!(calls(), [0, 4]);

        // Without a game, `ns` gets the locale of the system, and then the one of the game.
        let ns = connect(SystemProgramId::NS.0);
        assert_eq!(locale(&ns), german);
        assert_eq!(calls(), [0, 4]);
        PROCESSES.application.store(BROKEN_GAME, Relaxed);
        assert_eq!(locale(&ns), ("de".into(), RegionCode::AMERICA));
        assert_eq!(calls(), [0]);
        // Another session already knows what the system said about this game.
        let ns = connect(SystemProgramId::NS.0);
        assert_eq!(locale(&ns), ("de".into(), RegionCode::AMERICA));
        assert_eq!(calls(), []);
        PROCESSES.application.store(JAPANESE_GAME, Relaxed);
        assert_eq!(locale(&ns), ("de".into(), RegionCode::AMERICA));
        let ns = connect(SystemProgramId::NS.0);
        assert_eq!(locale(&ns), ("ja".into(), RegionCode::JAPAN));

        // Others talk to the system, which answers every time.
        let mut homebrew = MitmProcessInfo {
            program_id: JAPANESE_GAME,
            ..MitmProcessInfo::default()
        };
        homebrew.override_status.flags = OverrideFlags::HBL;
        for client in [
            RealClient::from(MANAGER.connect_as(NAME, homebrew)),
            connect(SystemProgramId::AM.0),
        ] {
            assert_eq!(locale(&client), german);
            assert_eq!(locale(&client), german);
            assert_eq!(calls(), [0, 4, 0, 4]);
        }
    });
}
