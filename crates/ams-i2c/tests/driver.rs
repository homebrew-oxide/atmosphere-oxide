// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the driver does with its controllers.

mod common;

use ams_dd::DeviceCode;
use ams_i2c::driver::BUSES;
use ams_i2c::{BusName, CommandList, Device, DeviceName, TransactionOption, device_code};
use ams_results::{Result, ddsf, i2c, sf};
use ams_tegra::i2c::{BUS_CLEAR_STATUS, TX_PACKET_FIFO};
use ams_util::TimeSpan;

use common::*;

const WHOLE: TransactionOption = TransactionOption::START.union(TransactionOption::STOP);

/// The number of events and a hash over them.
fn sum(events: &[Event]) -> (usize, u32) {
    let words = events.iter().flat_map(|event| match *event {
        Event::Read(offset) => [0, offset as u32, 0],
        Event::Write(offset, value) => [1, offset as u32, value],
        Event::Pause(microseconds) => [2, microseconds, 0],
        Event::OpenRegulator(device) => [3, device, 0],
        Event::SetVoltage(microvolts) => [4, microvolts, 0],
        Event::EnableVoltage(is_enabled) => [5, is_enabled.into(), 0],
        Event::Reset(device, is_asserted) => [6, device, is_asserted.into()],
        Event::SetRate(device, rate) => [7, device, rate],
        Event::DisableClock(device) => [8, device, 0],
        Event::Result(result) => [9, result, 0],
    });
    let hash = words.fold(0x811C_9DC5_u32, |hash, word| {
        (hash ^ word).wrapping_mul(0x0100_0193)
    });
    (events.len(), hash)
}

/// Uses a device in all possible ways.
fn run_everything(model: Model, device: DeviceCode) {
    let result = |result: Result| {
        model.log(Event::Result(
            result.map_or_else(|error| error.raw(), |()| 0),
        ));
    };
    let driver = model.driver();
    let session = driver.open_device(device).unwrap();
    result(Ok(()));
    let data: Vec<u8> = (0..70).map(|index| (index * 7 + 1) as u8).collect();
    for size in [1, 2, 4, 7, 40, 70] {
        result(session.send(&data[..size], WHOLE));
    }
    for size in [1, 3, 4, 9, 70] {
        let option = TransactionOption::from_bits_retain(size as u32 % 4);
        result(session.receive(&mut vec![0; size], option));
    }
    let mut commands = CommandList::new();
    commands
        .send(TransactionOption::START, &[0x12, 0x34])
        .unwrap();
    commands.sleep(200).unwrap();
    commands.receive(WHOLE, 4).unwrap();
    commands.receive(TransactionOption::STOP, 3).unwrap();
    commands.send(TransactionOption::STOP, &[9]).unwrap();
    result(session.execute_command_list(&mut [0; 7], commands.as_bytes()));
    session.set_retry_policy(1, 700);
    result(session.send(&data[..2], TransactionOption::empty()));
    driver.suspend_buses();
    driver.resume_power_bus();
    driver.resume_buses();
    result(session.send(&data[..1], TransactionOption::START));
    drop(session);
    result(Ok(()));
}

/// The sums come from the code of upstream with the same controller.
#[test]
fn accesses_match_upstream() {
    for (device, expected) in EXPECTED {
        for (scenario, expected) in SCENARIOS.into_iter().zip(expected) {
            let log = with_model(scenario, |model| {
                run_everything(model, device);
                model.take_log()
            });
            assert_eq!(sum(&log), expected, "{device:x?} {scenario:?}");
        }
    }
}

const EXPECTED: [(DeviceCode, [(usize, u32); 10]); 3] = [
    (
        device_code::MAX17050,
        [
            (392, 0xA952_7EFD),
            (391, 0xFFE5_68DF),
            (385, 0xD8E7_CDF1),
            (491, 0xEC96_8BBC),
            (5321, 0x88F1_F15C),
            (1208, 0x5D4A_E764),
            (2773, 0x6483_8647),
            (456, 0x1CB1_F022),
            (512, 0x843A_58C9),
            (544, 0x307D_6C7D),
        ],
    ),
    (
        device_code::BH1730,
        [
            (392, 0xA7EA_5DF9),
            (391, 0x8077_E9DD),
            (385, 0x4402_5667),
            (491, 0x9310_C5C4),
            (5321, 0x320A_7764),
            (1208, 0x982E_AC2C),
            (2773, 0xD77E_2E56),
            (456, 0x53D2_555C),
            (512, 0xDF9F_EC51),
            (544, 0x1133_2759),
        ],
    ),
    (
        device_code::MAX77620_PMIC,
        [
            (371, 0xA14D_A66A),
            (371, 0xA14D_A66A),
            (371, 0xA14D_A66A),
            (386, 0x8ED5_B2F9),
            (5090, 0x6AED_BB59),
            (983, 0xAB06_E501),
            (2647, 0x1BF0_D0B1),
            (399, 0x8AD0_DCC7),
            (491, 0x286D_FFBE),
            (523, 0xE4D3_C44A),
        ],
    ),
];

#[test]
fn packets_have_a_header() {
    with_model(Scenario::Normal, |model| {
        let session = model.driver().open_device(device_code::MAX17050).unwrap();
        model.take_log();
        session.write_register(0x20, 0x1234_u16).unwrap();
        // The type of the packet, its size minus one, and the address with the options.
        let header = [0x10, 2, 0x2_006C];
        assert_eq!(
            model.take_writes(TX_PACKET_FIFO),
            [&header[..], &[0x12_3420]].concat()
        );
        session
            .send(&[1, 2, 3, 4, 5], TransactionOption::START)
            .unwrap();
        assert_eq!(
            model.take_writes(TX_PACKET_FIFO),
            [0x10, 4, 0x3_006C, 0x0403_0201, 5]
        );
        assert_eq!(session.read_register::<u16>(0x21), Ok(0x0100));
        assert_eq!(
            model.take_writes(TX_PACKET_FIFO),
            [0x10, 0, 0x3_006C, 0x21, 0x10, 1, 0xA_006D]
        );
        assert_eq!(session.read_register::<u32>(0x21), Ok(0x0604_0200));
    });
}

#[test]
fn devices_share_the_power_of_their_bus() {
    with_model(Scenario::Normal, |model| {
        let driver = model.driver();
        let first = driver.open_device(device_code::MAX17050).unwrap();
        assert!(model.take_log().contains(&Event::EnableVoltage(true)));
        let second = driver.open_device(device_code::BQ24193).unwrap();
        let third = driver.open_device(device_code::MAX17050).unwrap();
        drop((first, second));
        assert!(model.take_log().is_empty());
        drop(third);
        let log = model.take_log();
        assert_eq!(log.last(), Some(&Event::EnableVoltage(false)));
        let _fourth = driver.open_device(device_code::BQ24193).unwrap();
        assert!(!model.take_log().is_empty());
    });
}

#[test]
fn bus_is_cleared_after_a_conflict() {
    with_model(Scenario::LostBus, |model| {
        let session = model.driver().open_device(device_code::MAX17050).unwrap();
        model.take_log();
        assert_eq!(session.send(&[1], WHOLE), Err(i2c::BUS_BUSY));
        let log = model.take_log();
        let is_status = |event: &&Event| **event == Event::Read(BUS_CLEAR_STATUS.offset());
        // Three tries of a millisecond, with ten microseconds for each look.
        assert_eq!(log.iter().filter(is_status).count(), 3 * 101);
    });
}

#[test]
fn transactions_are_tried_again() {
    with_model(Scenario::NoInterrupt, |model| {
        let session = model.driver().open_device(device_code::MAX17050).unwrap();
        for (tries, interval) in [(4, 5_000), (3, 700)] {
            model.take_log();
            let start = ams_svc_user::simulation::now();
            assert_eq!(session.receive(&mut [0; 2], WHOLE), Err(i2c::BUS_BUSY));
            let pauses = model
                .take_log()
                .into_iter()
                .filter(|event| matches!(event, Event::Pause(time) if *time >= 100_000));
            assert_eq!(pauses.count(), tries);
            let time = ams_svc_user::simulation::now() - start;
            let waits = 100_000 * tries as i64 + interval * (tries as i64 - 1);
            assert!((waits..waits + 2_000).contains(&time.as_micros()));
            session.set_retry_policy(2, 700);
        }
        // Nothing else waits for the bus after that.
        let start = ams_svc_user::simulation::now();
        drop(session);
        assert_eq!(ams_svc_user::simulation::now() - start, TimeSpan::ZERO);
    });
}

#[test]
fn damaged_requests_fail() {
    with_model(Scenario::Normal, |model| {
        let driver = model.driver();
        let unknown = driver.open_device(DeviceCode::new(1));
        assert_eq!(unknown.unwrap_err(), ddsf::DEVICE_CODE_NOT_FOUND);
        let session = driver.open_device(device_code::MAX17050).unwrap();
        model.take_log();
        assert_eq!(session.send(&[], WHOLE), Err(sf::PRECONDITION_VIOLATION));
        assert_eq!(
            session.receive(&mut [], WHOLE),
            Err(sf::PRECONDITION_VIOLATION)
        );
        for list in [
            &[][..],
            // The data ends too early, the command does not exist, and the buffer is too small.
            &[0xC0, 2, 1],
            &[0x03, 0],
            &[0xC1, 5],
            &[0xC1, 0],
        ] {
            assert_eq!(
                session.execute_command_list(&mut [0; 4], list),
                Err(sf::PRECONDITION_VIOLATION)
            );
        }
        assert!(model.take_log().is_empty());
    });
}

#[test]
fn names_have_device_codes() {
    for number in 0..=32 {
        let name = DeviceName::from_raw(number).unwrap();
        let code = name.device_code();
        let expected = match name {
            DeviceName::Nct72 => DeviceName::Tmp451,
            name => name,
        };
        assert_eq!(DeviceName::from_device_code(code), Some(expected));
        let is_on_power_bus = BUSES[4].devices.iter().any(|info| info.device_code == code);
        // Upstream leaves this one out.
        if name != DeviceName::PmicUnknownAula4_18 {
            assert_eq!(ams_i2c::is_power_bus_device(code), is_on_power_bus);
        }
    }
    assert_eq!(DeviceName::from_raw(33), None);
    for bus in &BUSES {
        let name = BusName::from_device_code(bus.device_code).unwrap();
        assert_eq!(name.device_code(), bus.device_code);
    }
}
