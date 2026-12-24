// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Connects the console with a development computer, and serves what programs do with it.

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

use ams_common::TargetFirmware;
use ams_htc::rpc::TaskTable;
use ams_htc::{Misc, MiscMemory, Observer};
use ams_htc_server::{HtcManager, HtcServer, monitor_power_state};
use ams_htcfs::{Client, ClientMemory, FileManager, FileObjects, FileServer};
use ams_htclow::{DeviceInfo, DriverType, Manager, ManagerMemory, UsbDriver, UsbMemory};
use ams_htcs_server::{HtcsManager, HtcsMemory, HtcsServer, HtcsService};
use ams_os::thread::system::{HTC_HTC_IPC, HTC_HTCFS_IPC, HTC_HTCS_IPC, HTC_MAIN};
use ams_os::thread::{self, ThreadStorages};
use ams_os::{abort_with, expect_success, target_firmware};
use ams_results::htclow::UNKNOWN_DRIVER_TYPE;
use ams_runtime::{SystemModule, system_module};
use ams_settings::{
    FactorySettings, FirmwareVersion, SettingsItemKey, SettingsName, SystemSettings,
};
use ams_sf::Object;
use ams_sm::ServiceManager;
use ams_tma::{IDeprecatedFileManager, IFileManager, IHtcManager, IHtcsManager};

/// Nothing allocates, but programs need a heap.
#[cfg(target_os = "horizon")]
#[global_allocator]
static HEAP: ams_mem::StaticHeap<0x1000> = ams_mem::StaticHeap::new();

static USB_MEMORY: UsbMemory = UsbMemory::new();
static USB: UsbDriver = UsbDriver::new(&USB_MEMORY);

static HTCLOW_MEMORY: ManagerMemory = ManagerMemory::new();
static HTCLOW: Manager = Manager::new(&HTCLOW_MEMORY);
static OBSERVER: Observer = Observer::new();

/// The clients share it, because it is by far the largest part of the program.
static TASKS: TaskTable = TaskTable::new();

static MISC_MEMORY: MiscMemory = MiscMemory::new();
static MISC: Misc = Misc::new(&HTCLOW, &TASKS, &MISC_MEMORY, &OBSERVER);

static FILES_MEMORY: ClientMemory = ClientMemory::new();
static FILES: Client = Client::new(&HTCLOW, &FILES_MEMORY);
static FILE_OBJECTS: FileObjects = FileObjects::new();

static SOCKETS_MEMORY: HtcsMemory = HtcsMemory::new();
static SOCKETS: HtcsService = HtcsService::new(&HTCLOW, &TASKS, &SOCKETS_MEMORY, &OBSERVER);

static HTC_MANAGER: HtcManager = HtcManager::new(&MISC, &FILES, &OBSERVER);
static FILE_MANAGER: FileManager = FileManager::new(&FILES, &FILE_OBJECTS);
static HTCS_MANAGER: HtcsManager = HtcsManager::new(&SOCKETS);

static HTC_SERVER: HtcServer = HtcServer::new();
static FILE_SERVER: FileServer = FileServer::new();
static HTCS_SERVER: HtcsServer = HtcsServer::new();

#[doc(alias = "NumHtcsIpcThreads")]
const HTCS_THREAD_COUNT: usize = 8;

/// The other two serve `htc` and `htcfs`.
static THREADS: ThreadStorages<{ 2 + HTCS_THREAD_COUNT }, 0x4000> = ThreadStorages::new();

struct Htc;

impl SystemModule for Htc {
    fn initialize() {
        #[cfg(target_os = "horizon")]
        ams_runtime::exosphere::check_api_version();
    }

    fn main() {
        thread::current().set_name(HTC_MAIN.name);
        let services = expect_success(ServiceManager::open());
        open_driver(&services);

        MISC.start();
        let port = services.register_service(
            ams_htc_server::SERVICE_NAME,
            ams_htc_server::MAX_SESSIONS as u32,
            false,
        );
        let object = Object::<dyn IHtcManager>::from_static(&HTC_MANAGER);
        HTC_SERVER.register_object(expect_success(port), object);

        FILES.start();
        let port = services.register_service(
            ams_htcfs::SERVICE_NAME,
            ams_htcfs::MAX_SESSIONS as u32,
            false,
        );
        let port = expect_success(port);
        if target_firmware() >= TargetFirmware::V6_0_0 {
            let object = Object::<dyn IFileManager>::from_static(&FILE_MANAGER);
            FILE_SERVER.register_object(port, object);
        } else {
            let object = Object::<dyn IDeprecatedFileManager>::from_static(&FILE_MANAGER);
            FILE_SERVER.register_object(port, object);
        }

        SOCKETS.start();
        let port = services.register_service(
            ams_htcs_server::SERVICE_NAME,
            ams_htcs_server::MAX_SESSIONS as u32,
            false,
        );
        let object = Object::<dyn IHtcsManager>::from_static(&HTCS_MANAGER);
        HTCS_SERVER.register_object(expect_success(port), object);

        let [htc, files] = [THREADS.slot(0), THREADS.slot(1)];
        expect_success(htc.spawn(&HTC_HTC_IPC.options(), || HTC_SERVER.run()));
        expect_success(files.spawn(&HTC_HTCFS_IPC.options(), || FILE_SERVER.run()));
        for thread in THREADS.slots().skip(2) {
            expect_success(thread.spawn(&HTC_HTCS_IPC.options(), || HTCS_SERVER.run()));
        }

        match monitor_power_state(&services, &HTCLOW) {
            Err(error) => abort_with(error),
        }
    }
}

fn open_driver(services: &ServiceManager) {
    let settings = expect_success(SystemSettings::open(services));
    let factory = expect_success(FactorySettings::open(services));

    let mut transport = [0; 0x10];
    let name = SettingsName::new("bsp0");
    let key = SettingsItemKey::new("tm_transport");
    let size = expect_success(settings.read_item(&name, &key, &mut transport));
    if choose_driver(&transport[..size.min(transport.len())]) != DriverType::Usb {
        // Upstream has no drivers for the others either.
        abort_with(UNKNOWN_DRIVER_TYPE);
    }

    let hardware_type = expect_success(factory.configuration_id1());
    let mut target_name = [0; 0x40];
    let name = SettingsName::new("target_manager");
    let key = SettingsItemKey::new("device_name");
    expect_success(settings.read_item(&name, &key, &mut target_name));
    let serial_number = factory.serial_number();
    let firmware = expect_success(settings.firmware_version());
    let device = DeviceInfo::new(
        text(hardware_type.as_bytes()),
        text(&target_name),
        serial_number
            .as_ref()
            .map_or("", |number| text(number.as_bytes())),
        firmware_name(&firmware),
    );
    expect_success(HTCLOW.open_driver(&USB, &device));
}

/// Returns the full name of the system, which is what tools on the computer show.
fn firmware_name(version: &FirmwareVersion) -> &str {
    text(&version.display_title)
}

/// Returns the start of a string that is valid and has no zero.
fn text(bytes: &[u8]) -> &str {
    let bytes = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    match str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or_default(),
    }
}

/// Finds the driver that the value of the setting asks for.
#[doc(alias = "GetHtclowDriverType")]
fn choose_driver(transport: &[u8]) -> DriverType {
    let mut name = [0; 0x10];
    let len = transport.len().min(name.len() - 1);
    name[..len].copy_from_slice(&transport[..len]);
    name.make_ascii_lowercase();
    let name = text(&name);
    if name.contains("usb") {
        DriverType::Usb
    } else if name.contains("hb") {
        DriverType::HostBridge
    } else if name.contains("plainchannel") {
        DriverType::PlainChannel
    } else {
        // This is also for sockets. They need the network, which only comes after this program has
        // answered the first request about the power state.
        DriverType::Usb
    }
}

system_module!(Htc, name = "htc");

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;

    use super::*;

    #[test]
    fn the_setting_chooses_the_driver() {
        for (transport, driver) in [
            (&b""[..], DriverType::Usb),
            (b"usb\0", DriverType::Usb),
            (b"HB\0", DriverType::HostBridge),
            (b"PlainChannel\0", DriverType::PlainChannel),
            (b"my USB, not hb\0", DriverType::Usb),
            (b"socket\0", DriverType::Usb),
            (b"\0hb", DriverType::Usb),
            // The last byte is always a zero.
            (b"123456789 1234hb", DriverType::Usb),
            (b"\xFF\xFF", DriverType::Usb),
        ] {
            assert_eq!(choose_driver(transport), driver, "{transport:?}");
        }
    }

    #[test]
    fn the_computer_gets_the_name_of_the_system() {
        let mut version = FirmwareVersion::zeroed();
        version.display_version[..6].copy_from_slice(b"20.1.5");
        version.display_title[..19].copy_from_slice(b"System for NX 20.1.");
        assert_eq!(firmware_name(&version), "System for NX 20.1.");
    }

    #[test]
    fn texts_end_where_they_are_not_valid() {
        assert_eq!(text(b"name\0more"), "name");
        assert_eq!(text(b"name"), "name");
        assert_eq!(text(b"ab\xFFcd"), "ab");
    }
}
