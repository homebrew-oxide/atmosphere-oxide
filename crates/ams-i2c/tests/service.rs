// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client and the service on the driver.

mod common;

use std::cell::Cell;

use ams_common::TargetFirmware;
use ams_dd::DeviceCode;
use ams_i2c::client::Client;
use ams_i2c::server::{Manager, ServedDevice};
use ams_i2c::{
    Device, DeviceName, IManager, ManagerClient, SessionClient, TransactionOption, device_code,
};
use ams_os::set_target_firmware;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{Result, ddsf, sf};
use ams_sf::{Object, ObjectPool, ServerManager, Session};
use ams_tegra::i2c::TX_PACKET_FIFO;

use common::*;

const WHOLE: TransactionOption = TransactionOption::START.union(TransactionOption::STOP);

type Server = ServerManager<0, 6, 0x400>;

fn open_device(code: DeviceCode) -> Result<TestDevice> {
    DRIVER.with(Cell::get).unwrap().open_device(code)
}

thread_local! {
    /// The driver of the test that runs on this server.
    static DRIVER: Cell<Option<&'static TestDriver>> = const { Cell::new(None) };
}

/// Runs a test with a server that has room for two open devices.
fn with_service(firmware: TargetFirmware, test: impl FnOnce(Model, &dyn Fn() -> Session)) {
    with_model(Scenario::Normal, |model| {
        set_target_firmware(firmware);
        let server: &'static Server = shared(Server::new());
        let sessions: &'static ObjectPool<ServedDevice<TestDevice>, 2> = shared(ObjectPool::new());
        let storage = shared(ThreadStorage::<0x8000>::new());
        let driver = model.driver();
        let thread = storage.spawn(&ThreadOptions::new("server", 16), move || {
            DRIVER.set(Some(driver));
            server.run();
        });
        let manager = shared(Manager::new(open_device, sessions));
        test(model, &|| {
            let object = Object::<dyn IManager>::from_static(manager);
            Session::new(server.connect(object).unwrap()).unwrap()
        });
        server.request_stop();
        thread.unwrap().join();
        assert!(sessions.is_empty());
        set_target_firmware(TargetFirmware::CURRENT);
    });
}

#[test]
fn client_uses_devices() {
    for firmware in [TargetFirmware::V5_1_0, TargetFirmware::V6_0_0] {
        with_service(firmware, |model, connect| {
            let client = Client::new(connect(), connect());
            let gauge = client.open_device(device_code::MAX17050).unwrap();
            let regulator = client.open_device(device_code::MAX77620_PMIC).unwrap();
            model.take_log();
            gauge.write_register(0x20, 0x1234_u16).unwrap();
            assert_eq!(
                model.take_writes(TX_PACKET_FIFO),
                [0x10, 2, 0x2_006C, 0x12_3420]
            );
            assert_eq!(regulator.read_register::<u8>(4), Ok(0));
            assert_eq!(gauge.read_register::<u32>(4), Ok(0x0604_0200));
            let mut data = [0; 9];
            gauge.receive(&mut data, WHOLE).unwrap();
            assert_eq!(data, [0, 3, 6, 9, 0, 4, 8, 12, 0]);
            assert_eq!(gauge.send(&[], WHOLE), Err(sf::PRECONDITION_VIOLATION));
            if firmware >= TargetFirmware::V6_0_0 {
                gauge.set_retry_policy(1, 100);
            }

            let full = client.open_device(device_code::BQ24193);
            assert_eq!(full.unwrap_err(), ddsf::OUT_OF_RESOURCE);
            drop(regulator);
            let unknown = client.open_device(DeviceCode::new(1));
            assert_eq!(unknown.unwrap_err(), ddsf::DEVICE_CODE_NOT_FOUND);
            drop(gauge);
            // The next answer comes after the server noticed that the session is gone.
            let charger = client.open_device(device_code::BQ24193).unwrap();
            charger.send(&[1], WHOLE).unwrap();
        });
    }
}

#[test]
fn old_commands_do_the_same() {
    with_service(TargetFirmware::V5_1_0, |model, connect| {
        let manager = ManagerClient::from(connect());
        let open = |name: DeviceName| manager.open_session(name as u32);
        let gauge: SessionClient<Session> = open(DeviceName::Max17050).unwrap().unwrap();
        model.take_log();
        gauge.send_old(&[1, 2], WHOLE.bits()).unwrap();
        assert_eq!(
            model.take_writes(TX_PACKET_FIFO),
            [0x10, 1, 0x2_006C, 0x201]
        );
        let mut data = [0; 3];
        gauge.receive_old(&mut data, WHOLE.bits()).unwrap();
        assert_eq!(data, [0, 1, 2]);
        let commands = [0x40, 1, 7, 0xC1, 3];
        gauge
            .execute_command_list_old(&mut data, &commands)
            .unwrap();
        assert_eq!(data, [0, 2, 4]);
        let long = [0; 0x101];
        assert_eq!(
            gauge.execute_command_list_old(&mut data, &long),
            Err(sf::PRECONDITION_VIOLATION)
        );
        assert_eq!(
            gauge.receive_old(&mut [0; 0x1001], WHOLE.bits()),
            Err(sf::PRECONDITION_VIOLATION)
        );
        assert_eq!(manager.has_device(10), Err(sf::NOT_SUPPORTED));
        assert_eq!(
            manager.open_session(99).unwrap_err(),
            ddsf::DEVICE_CODE_NOT_FOUND
        );
    });
}
