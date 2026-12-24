// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The user prefers the restart of the system.

use ams_bpc_mitm::MODULE;
use ams_mitm_core::*;
use ams_mitm_mock::{KEY_SOURCES, MockConsole};
use ams_ncm_types::SystemProgramId;
use ams_os::set_target_firmware;
use ams_sf::*;
use ams_sm::{MitmProcessInfo, ServiceName};
use ams_sm_mock::{MockServices, spawn};
use ams_svc_user::simulation;

interface! {
    trait IReal(0) => RealClient {
        [1] fn reboot_system(&self) -> Result<u32>;
    }
}

struct Real;

impl IReal for Real {
    fn reboot_system(&self) -> Result<u32> {
        Ok(5)
    }
}

/// Before 2.0.0 the service has another name.
#[test]
fn the_system_restarts_the_console() {
    static MANAGER: MockServices = MockServices::new();
    static SERVER: ServerManager<1, 4> = ServerManager::new();
    const NAME: ServiceName = ServiceName::new("bpc:c");
    let console: &'static MockConsole = Box::leak(Box::new(MockConsole::new()));
    let settings = "[atmosphere]\npower_menu_reboot_function = str!Normal";
    let path = "/atmosphere/config/system_settings.ini";
    console.sd_card.add(path, settings);

    simulation::run(|| {
        set_target_firmware(TargetFirmware::V1_0_0);
        MANAGER.start();
        MANAGER.serve(NAME, &SERVER, Object::<dyn IReal>::from_static(&Real));
        set_up(console, KEY_SOURCES);
        initialization::start_initialize();
        core::mem::forget(spawn(|| run_modules(&[&MODULE])));

        let info = MitmProcessInfo {
            program_id: SystemProgramId::AM.0,
            ..MitmProcessInfo::default()
        };
        let client = RealClient::from(MANAGER.connect_as(NAME, info));
        assert_eq!(client.reboot_system(), Ok(5));
        assert_eq!(console.reboots(), []);
    });
}
