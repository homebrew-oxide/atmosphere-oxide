// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The user does not want any redirections.

use ams_dns_mitm::MODULE;
use ams_mitm_core::{initialization, run_modules, set_up};
use ams_mitm_mock::{KEY_SOURCES, MockConsole};
use ams_sm::{ServiceManager, ServiceName};
use ams_sm_mock::MockServices;
use ams_svc_user::simulation;

#[test]
fn programs_talk_to_the_real_service() {
    static MANAGER: MockServices = MockServices::new();
    let console: &'static MockConsole = Box::leak(Box::new(MockConsole::new()));
    let settings = "[atmosphere]\nenable_dns_mitm = u8!0x0";
    let path = "/atmosphere/config/system_settings.ini";
    console.sd_card.add(path, settings);

    simulation::run(|| {
        MANAGER.start();
        set_up(console, KEY_SOURCES);
        initialization::start_initialize();
        run_modules(&[&MODULE]);
        let services = ServiceManager::open().unwrap();
        assert_eq!(services.has_mitm(ServiceName::new("sfdnsres")), Ok(false));
        assert_eq!(console.sd_card.get("/atmosphere/hosts/default.txt"), None);
    });
}
