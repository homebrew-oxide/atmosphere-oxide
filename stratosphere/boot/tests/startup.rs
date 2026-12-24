// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the program does before the rest of the system starts.

mod console;

use ams_common::TargetFirmware;
use ams_os::set_target_firmware;
use ams_smc::HardwareType;
use ams_spl::{BootReason, BootReasonValue};
use ams_svc_user::simulation;
use ams_util::TimeSpan;
use console::Event::{End, Hide, Reason, RepairImages, Show};
use console::{Console, End as How, Event, PLLU_BASE};

fn start_with(version: TargetFirmware, console: &Console) -> Vec<(i64, Event)> {
    simulation::run(|| {
        set_target_firmware(version);
        console.start()
    })
}

fn start(console: &Console) -> Vec<(i64, Event)> {
    start_with(TargetFirmware::CURRENT, console)
}

const fn reason(power_intr: u8, rtc_intr: u8, reason: BootReason) -> Event {
    Reason(BootReasonValue {
        power_intr,
        rtc_intr,
        nv_erc: 0,
        boot_reason: reason as u8,
    })
}

const ON_KEY: Event = reason(0x08, 0, BootReason::OnKey);
const AC_OK: Event = reason(0x80, 0, BootReason::AcOk);
const RTC_ALARM_2: Event = reason(0, 0x04, BootReason::RtcAlarm2);

/// What the display needs from the power chip.
const DISPLAY_SUPPLY: [(u8, u16); 3] = [(0x18, 0x3A), (0x1F, 0x71), (0x23, 0xD0)];

#[test]
fn shows_the_splash_screen_for_two_seconds() {
    let console = Console::new(HardwareType::IOWA);
    let expected = [
        (16, ON_KEY),
        (316, Show(100)),
        (2446, Hide),
        (2446, RepairImages),
        (2446, End(How::Done)),
    ];
    assert_eq!(start(&console), expected);

    assert_eq!(console.rtc.take_writes(), [(0x04, 0x10)]);
    assert_eq!(console.pmic.take_writes(), DISPLAY_SUPPLY);
    let expected = [
        (2, 0x00),
        (2, 0x00),
        (3, 0x00),
        (3, 0x00),
        (1, 0x00),
        (5, 0x00),
        (5, 0x00),
        (1, 0x40),
        (0, 0x02),
        (1, 0x40),
        (0, 0x02),
        (1, 0x50),
        (2, 0x60),
        (4, 0xB0),
    ];
    assert_eq!(console.charger.take_writes(), expected);
    let expected = [(0x3F, 0xE000), (0x1D, 0)];
    assert_eq!(console.gauge.take_writes(), expected);
}

#[test]
fn first_version_does_not_learn_the_reason() {
    let console = Console::new(HardwareType::ICOSA);
    let events = start_with(TargetFirmware::V1_0_0, &console);
    assert_eq!(events[0], (316, Show(100)));
}

#[test]
fn turns_off_with_an_empty_battery() {
    let console = Console::new(HardwareType::ICOSA);
    console.set_charge(|_| 1);
    let expected = [
        (16, ON_KEY),
        (316, Show(100)),
        (2446, Hide),
        (2746, Show(25)),
        (7876, Hide),
        (7876, End(How::ShutDown)),
    ];
    assert_eq!(start(&console), expected);
}

#[test]
fn starts_with_an_empty_gauge_but_enough_voltage() {
    for (millivolts, is_charging, end) in [
        (3640, false, How::ShutDown),
        (3660, false, How::Done),
        (4010, true, How::Done),
    ] {
        let console = Console::new(HardwareType::ICOSA);
        console.set_charge(|_| 1);
        console.set_voltage(millivolts);
        if is_charging {
            console.connect_charger();
        }
        let (_, last) = start(&console).pop().unwrap();
        assert_eq!(last, End(end), "{millivolts}");
    }
}

#[test]
fn charges_until_the_battery_has_enough() {
    const MINUTE: TimeSpan = TimeSpan::from_secs(60);

    let console = Console::new(HardwareType::ICOSA);
    console.connect_charger();
    console.set_charge(|time| if time < MINUTE { 1 } else { 3 });
    let expected = [
        (16, ON_KEY),
        (316, Show(100)),
        (2446, Hide),
        (2746, Show(25)),
        (60_136, Hide),
        (60_136, RepairImages),
        (60_136, End(How::Done)),
    ];
    assert_eq!(start(&console), expected);
}

#[test]
fn power_button_restarts_a_charging_console() {
    for (hardware_type, end) in [
        (HardwareType::ICOSA, How::RestartWithPayload),
        (HardwareType::HOAG, How::Restart),
    ] {
        let console = Console::new(hardware_type);
        console.connect_charger();
        console.pmic.on_read(0x0B, |time| match time.as_millis() {
            0..1000 => 0x80,
            1000..10_000 => 0,
            _ => 0x08,
        });
        console.set_charge(|_| 2);
        let expected = [
            (16, AC_OK),
            (316, Show(25)),
            (10_146, Hide),
            (10_146, End(end)),
        ];
        assert_eq!(start(&console), expected);
    }
}

#[test]
fn sleeping_console_charges_without_the_display() {
    const MINUTE: TimeSpan = TimeSpan::from_secs(60);

    let console = Console::new(HardwareType::HOAG);
    console.connect_charger();
    console.pmic.on_read(0x0B, |_| 0);
    console.rtc.preset(0x00, 0x04);
    console.set_charge(|time| if time < MINUTE { 90 } else { 99 });
    let expected = [(16, RTC_ALARM_2), (60_016, End(How::ShutDown))];
    assert_eq!(start(&console), expected);
}

#[test]
fn turns_off_without_a_battery() {
    let console = Console::new(HardwareType::HOAG);
    console.gauge.preset(0x00, 0x08);
    let (_, last) = start(&console).pop().unwrap();
    assert_eq!(last, End(How::ShutDown));
    let expected = [&DISPLAY_SUPPLY[..], &[(0x42, 0x00), (0x41, 0x80)]].concat();
    assert_eq!(console.pmic.take_writes(), expected);
}

#[test]
fn model_without_battery_and_display() {
    let console = Console::new(HardwareType::CALCIO);
    console.gauge.is_broken.set(true);
    console.charger.is_broken.set(true);
    let expected = [(16, ON_KEY), (16, RepairImages), (16, End(How::Done))];
    assert_eq!(start(&console), expected);
}

#[test]
fn restarts_without_the_clock_for_usb() {
    let console = Console::new(HardwareType::AULA);
    console.clk_rst.preset(PLLU_BASE, 0);
    assert_eq!(start(&console), [(1000, End(How::Restart))]);
}

#[test]
fn restarts_after_a_repair() {
    for (hardware_type, end) in [
        (HardwareType::ICOSA, How::RestartWithPayload),
        (HardwareType::AULA, How::Restart),
        (HardwareType::CALCIO, How::Restart),
    ] {
        let console = Console::new(hardware_type);
        console.needs_repair.set(true);
        let events = start(&console);
        let [.., (_, RepairImages), (_, last)] = events[..] else {
            panic!("no repair in {events:?}")
        };
        assert_eq!(last, End(end));
    }
}
