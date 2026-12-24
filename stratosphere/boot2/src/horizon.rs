// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_boot2::{PostSdCardSystem, launch_post_sd_card_boot_programs};
use ams_cfg::SdCard;
use ams_cfg_console::RemoteSdCard;
use ams_dd::DeviceCode;
use ams_fs::ContentStorageId;
use ams_fs_client::initialize_for_system;
use ams_gpio::client::Client;
use ams_gpio::{Direction, Pad, Value};
use ams_mem::StaticHeap;
use ams_ncm::{ContentManager, RemoteContentManager};
use ams_ncm_types::ProgramId;
use ams_os::expect_success;
use ams_os::thread::system::BOOT2_MAIN;
use ams_os::thread::{self, ThreadStorage};
use ams_pm::{BootModes, Information, Shell};
use ams_results::Result;
use ams_runtime::exosphere::check_api_version;
use ams_runtime::{SystemModule, system_module};
use ams_settings::{SettingsItemKey, SettingsName, SystemSettings};
use ams_sf::Session;
use ams_sm::{ServiceManager, ServiceName};

struct Console<'a> {
    services: &'a ServiceManager,
    boot_modes: BootModes,
    processes: Information,
    settings: SystemSettings,
    pads: Client,
    contents: RemoteContentManager,
}

impl PostSdCardSystem for Console<'_> {
    fn activate_system_content_storage(&self) -> Result {
        let storage = ContentStorageId::SYSTEM;
        self.contents.activate_fs_content_storage(storage)
    }

    fn read_setting(
        &self,
        name: &SettingsName,
        key: &SettingsItemKey,
        value: &mut [u8],
    ) -> Result<usize> {
        self.settings.read_item(name, key, value)
    }

    fn is_button_pressed(&self, button: DeviceCode) -> bool {
        let Ok(pad) = self.pads.open_pad(button) else {
            return false;
        };
        expect_success(pad.set_direction(Direction::Input));
        expect_success(pad.value()) == Value::Low
    }

    fn set_maintenance_boot(&self) -> Result {
        self.boot_modes.set_maintenance_boot()
    }

    fn declare_future_mitm(&self, name: ServiceName) -> Result {
        self.services.declare_future_mitm(name)
    }

    fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool> {
        self.processes.has_launched_boot_program(program_id)
    }
}

/// Has the session with the file system server and the open files of the SD card.
#[global_allocator]
static HEAP: StaticHeap<0x2000> = StaticHeap::new();

/// The stack of the main thread, which `boot2.json` sets, is too small for the lists of files.
static LAUNCHER_THREAD: ThreadStorage<0x8000> = ThreadStorage::new();

fn run() {
    let services = expect_success(ServiceManager::open());
    initialize_for_system();
    let system = Console {
        services: &services,
        boot_modes: expect_success(BootModes::open(&services)),
        processes: expect_success(Information::open(&services)),
        settings: expect_success(SystemSettings::open(&services)),
        pads: {
            let session = services.get_service(ServiceName::new("gpio"));
            Client::new(expect_success(session.and_then(Session::new)))
        },
        contents: expect_success(RemoteContentManager::new(&services)),
    };
    let launcher = expect_success(Shell::open(&services));
    let sd_card = SdCard::new(RemoteSdCard::new(&services));
    check_api_version();

    launch_post_sd_card_boot_programs(&launcher, &system, &sd_card);
}

struct BootLauncher;

impl SystemModule for BootLauncher {
    fn main() {
        thread::current().set_name(BOOT2_MAIN.name);
        expect_success(LAUNCHER_THREAD.spawn(&BOOT2_MAIN.options(), run)).join();
    }
}

system_module!(BootLauncher, name = "boot2");
