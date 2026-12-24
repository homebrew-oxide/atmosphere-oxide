// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_mitm_core::{initialization, run_modules, set_up};
use ams_mitm_mock::{KEY_SOURCES, MockConsole};
use ams_ncm_types::{ProgramId, ProgramLocation, WebAppletId};
use ams_ns_mitm::MODULE;
use ams_os::set_target_firmware;
use ams_sf::*;
use ams_sm::{MitmProcessInfo, OverrideFlags, OverrideStatus, ServiceName};
use ams_sm_mock::{MockServices, spawn};

pub const HBL: ProgramId = ProgramId(0x0100_0000_0001_0000);
/// Has a folder with pages on the SD card.
pub const GUIDE: ProgramId = ProgramId(0x0100_0000_0002_0000);
/// Has pages itself.
pub const GAME: ProgramId = ProgramId(0x0100_0000_0003_0000);
pub const OTHER: ProgramId = ProgramId(0x0100_0000_0004_0000);

interface! {
    trait IInformation(0) => InformationClient {
        [65000] fn process_id(&self, program_id: ProgramId) -> Result<u64>;
        [65002] fn process_info(&self, process_id: u64)
            -> Result<(ProgramLocation, OverrideStatus)>;
    }
}

struct Information;

impl IInformation for Information {
    fn process_id(&self, program_id: ProgramId) -> Result<u64> {
        Ok(program_id.0 >> 16)
    }

    fn process_info(&self, process_id: u64) -> Result<(ProgramLocation, OverrideStatus)> {
        let mut status = OverrideStatus::default();
        if process_id == HBL.0 >> 16 {
            status.flags = OverrideFlags::HBL;
        }
        Ok((ProgramLocation::default(), status))
    }
}

static MANAGER: MockServices = MockServices::new();

/// Starts the program in front of a service.
pub fn start<I: ?Sized + Interface<Protocol = Cmif>>(
    name: ServiceName,
    version: TargetFirmware,
    real: Object<I>,
) {
    static SERVER: ServerManager<1, 0x20> = ServerManager::new();
    static INFORMATION: ServerManager<1, 4> = ServerManager::new();
    let console: &'static MockConsole = Box::leak(Box::new(MockConsole::new()));
    let page = format!("/atmosphere/contents/{GUIDE}/manual_html/html-document/index.html");
    console.sd_card.add(&page, "page");

    set_target_firmware(version);
    MANAGER.start();
    MANAGER.serve(name, &SERVER, real);
    let information = Object::<dyn IInformation>::from_static(&Information);
    MANAGER.serve(ServiceName::new("pm:info"), &INFORMATION, information);
    set_up(console, KEY_SOURCES);
    initialization::start_initialize();
    core::mem::forget(spawn(|| run_modules(&[&MODULE])));
}

pub fn connect(name: ServiceName, program_id: impl Into<ProgramId>) -> Session {
    let client = MitmProcessInfo {
        program_id: program_id.into().0,
        ..MitmProcessInfo::default()
    };
    MANAGER.connect_as(name, client)
}

pub fn web_applet() -> ProgramId {
    WebAppletId::OFFLINE_WEB.into()
}
