// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The accesses of the driver to fake registers.

use ams_dd::DeviceCode;
use ams_ddsf::AccessMode;
use ams_exo_mock::{Block, Bus, Event};
use ams_exo_soc::fuse::HardwareType;
use ams_gpio::driver::{Driver, PADS, set_initial_pad_config, set_initial_wake_config};
use ams_gpio::{Direction, InterruptMode, Pad, PadName, Value, device_code};
use ams_results::{ddsf, gpio};
use ams_tegra::gpio::{Gpio, Port};
use ams_wec::WakeController;

const OFF: usize = 0x80;

fn setup() -> (Bus, Block<Gpio>, Driver<Block<Gpio>>) {
    let bus = Bus::new();
    let registers = bus.block("gpio");
    (bus, registers.clone(), Driver::new(registers))
}

fn writes<const N: usize>(list: [(usize, u32); N]) -> [(&'static str, usize, u32); N] {
    list.map(|(offset, value)| ("gpio", offset, value))
}

#[test]
fn first_session_takes_the_pin() {
    let (bus, _, driver) = setup();
    // Port H is the last one of the second controller.
    let first = driver.open_pad(device_code::BT_RST, AccessMode::READ);
    assert_eq!(bus.take_writes(), writes([(0x10C + OFF, 0x1010)]));
    let second = driver.open_pad(device_code::BT_RST, AccessMode::READ_WRITE);
    assert!(first.is_ok() && second.is_ok());
    // Only one session may write, so this one is shared.
    assert!(
        driver
            .open_pad(device_code::BT_RST, AccessMode::WRITE)
            .is_ok()
    );
    assert!(bus.take().is_empty());
    drop((first, second));
    assert!(bus.take().is_empty());
    let _third = driver
        .open_pad(device_code::BT_RST, AccessMode::READ)
        .unwrap();
    assert_eq!(bus.take().len(), 1);
}

#[test]
fn pads_have_direction_and_value() {
    let (bus, registers, driver) = setup();
    // Port X is the last one of the sixth controller.
    let pad = driver
        .open_pad(device_code::BUTTON_VOL_UP, AccessMode::READ_WRITE)
        .unwrap();
    bus.take();
    pad.set_direction(Direction::Output).unwrap();
    pad.set_value(Value::High).unwrap();
    pad.set_value(Value::Low).unwrap();
    pad.set_direction(Direction::Input).unwrap();
    let expected = [
        (0x51C + OFF, 0x4040),
        (0x52C + OFF, 0x4040),
        (0x52C + OFF, 0x4000),
        (0x51C + OFF, 0x4000),
    ];
    assert_eq!(bus.take_writes(), writes(expected));

    assert_eq!(pad.direction(), Ok(Direction::Input));
    registers.preset(Port::X.output_enable(), 0x40);
    assert_eq!(pad.direction(), Ok(Direction::Output));
    registers.preset(Port::X.output(), 0xFF);
    registers.preset(Port::X.input(), 0xBF);
    assert_eq!(pad.value(), Ok(Value::Low));
    registers.preset(Port::X.input(), 0x40);
    assert_eq!(pad.value(), Ok(Value::High));
}

#[test]
fn interrupt_modes_use_three_bits() {
    let (bus, registers, driver) = setup();
    let pad = driver
        .open_pad(device_code::BATT_MGIC_IRQ, AccessMode::READ_WRITE)
        .unwrap();
    bus.take();
    registers.preset(Port::Y.interrupt_level(), 0xFFFF_FFFF);
    for (mode, value) in [
        (InterruptMode::LowLevel, 0xFFFE_FEFE),
        (InterruptMode::HighLevel, 0xFFFE_FEFF),
        (InterruptMode::RisingEdge, 0xFFFE_FFFF),
        (InterruptMode::FallingEdge, 0xFFFE_FFFE),
        (InterruptMode::AnyEdge, 0xFFFF_FFFE),
    ] {
        pad.set_interrupt_mode(mode).unwrap();
        assert_eq!(bus.take(), [Event::Write("gpio", 0x660, value)]);
        assert_eq!(pad.interrupt_mode(), Ok(mode));
    }
}

#[test]
fn sessions_need_access() {
    let (bus, _, driver) = setup();
    let denied = Err(ddsf::PERMISSION_DENIED);
    let pad = driver
        .open_pad(device_code::SD_CD, AccessMode::READ)
        .unwrap();
    assert!(pad.value().is_ok() && pad.direction().is_ok());
    assert_eq!(pad.set_value(Value::Low), denied);
    let pad = driver
        .open_pad(device_code::SD_CD, AccessMode::WRITE)
        .unwrap();
    assert!(pad.set_direction(Direction::Input).is_ok());
    assert_eq!(pad.value().map(drop), denied);
    // The service passes on what the client sends.
    let mode = AccessMode::READ_WRITE_SHARED;
    let pad = driver.open_pad(device_code::SD_CD, mode).unwrap();
    bus.take();
    assert_eq!(pad.value().map(drop), denied);
    assert_eq!(pad.set_value(Value::Low), denied);
    assert!(bus.take().is_empty());
}

#[test]
fn some_pads_cannot_be_opened() {
    let (_, _, driver) = setup();
    let open = |code| driver.open_pad(code, AccessMode::READ).map(drop);
    assert_eq!(open(DeviceCode::new(1)), Err(ddsf::DEVICE_CODE_NOT_FOUND));
    assert_eq!(open(device_code::PMU_IRQ), Err(gpio::DEVICE_NOT_FOUND));
}

#[test]
fn names_convert_both_ways() {
    for number in 0..200 {
        if let Some(name) = PadName::from_raw(number) {
            assert_eq!(name as u32, number);
            let back = PadName::from_device_code(name.device_code()).unwrap();
            assert_eq!(back.device_code(), name.device_code());
        }
    }
    assert_eq!(PadName::from_device_code(device_code::GPIO_PORT_C7), None);
}

#[test]
fn initial_configurations_match_the_console() {
    // The number of accesses and a checksum, from upstream's functions.
    for (hardware_type, pads, wake_events) in EXPECTED {
        let bus = Bus::new();
        set_initial_pad_config(&bus.block("gpio"), hardware_type);
        assert_eq!(checksum(&bus), pads, "{hardware_type:?}");
        let controller = WakeController::new(bus.block("pmc"));
        bus.take();
        set_initial_wake_config(&controller, hardware_type);
        assert_eq!(checksum(&bus), wake_events, "{hardware_type:?}");
    }
}

type Checksum = (usize, u32);

const EXPECTED: [(HardwareType, Checksum, Checksum); 5] = [
    (HardwareType::Icosa, (143, 0x59b80f6c), (147, 0xce15e17a)),
    (HardwareType::Hoag, (148, 0x4786f67f), (150, 0x841501f1)),
    (HardwareType::Iowa, (141, 0xe39a4000), (147, 0xce15e17a)),
    (HardwareType::Calcio, (79, 0xf1a6c9a6), (147, 0xf552e56)),
    (HardwareType::Aula, (116, 0x93c3a533), (150, 0xd0dd76f1)),
];

fn checksum(bus: &Bus) -> Checksum {
    let writes = bus.take_writes();
    let words = writes
        .iter()
        .flat_map(|(_, offset, value)| [*offset as u32, *value]);
    let hash = words.fold(0x811C_9DC5_u32, |hash, word| {
        (hash ^ word).wrapping_mul(0x0100_0193)
    });
    (writes.len(), hash)
}

#[test]
fn only_one_pad_has_no_pin() {
    let mut without_pin = PADS.iter().filter(|pad| pad.pin.is_none());
    assert_eq!(
        without_pin.next().unwrap().device_code,
        device_code::PMU_IRQ
    );
    assert_eq!(without_pin.next(), None);
}
