// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The writes to a fake power management controller.

use ams_exo_mock::{Block, Bus};
use ams_tegra::pmc::{CNTRL, CNTRL2, DPD_PADS_ORIDE, Pmc};
use ams_wec::{WakeController, WakeEvent, WakeEventLevel};

const LVL: usize = 0x10;
const LVL2: usize = 0x164;
const AUTO: usize = 0xDC;
const AUTO2: usize = 0x170;

fn setup() -> (Bus, Block<Pmc>) {
    let bus = Bus::new();
    let pmc = bus.block("pmc");
    (bus, pmc)
}

#[test]
fn start_writes_the_configuration() {
    let (bus, pmc) = setup();
    pmc.preset(CNTRL, 0xF000_0FFF);
    pmc.preset(CNTRL2, 0x200);
    pmc.preset(DPD_PADS_ORIDE, 0xFFFF_FFFF);
    WakeController::new(&pmc);
    let writes = [
        (0x4D8, 0),
        (0x40, 0x0800_8800),
        (0x0, 0xF000_0FFF),
        (0x0, 0xF000_0BFF),
        (0x0, 0xF000_0BFF),
        (0x0, 0xF000_0AFF),
        (0x0, 0xF000_0ABF),
        (0x0, 0xF000_0A9F),
        (0x440, 0x4200),
        (0x440, 0x4000),
        (0x440, 0x4001),
        (0x0, 0xF000_0A1F),
        (0x1C, 0xFFEF_FFFF),
    ];
    let writes = writes.map(|(offset, value)| ("pmc", offset, value));
    assert_eq!(bus.take_writes(), writes);
}

#[test]
fn level_and_enable_bits_are_in_the_right_register() {
    let (bus, pmc) = setup();
    let controller = WakeController::new(&pmc);
    bus.take();
    for (event, level, writes) in [
        (
            WakeEvent::McuIrq,
            WakeEventLevel::Low,
            [(AUTO, 0), (LVL, 0)],
        ),
        (
            WakeEvent::McuIrq,
            WakeEventLevel::High,
            [(AUTO, 0), (LVL, 0x20)],
        ),
        (
            WakeEvent::McuIrq,
            WakeEventLevel::Auto,
            [(LVL, 0), (AUTO, 0x20)],
        ),
        (
            WakeEvent::MotionInt,
            WakeEventLevel::High,
            [(AUTO2, 0), (LVL2, 1 << 31)],
        ),
        (
            WakeEvent::MotionInt,
            WakeEventLevel::Auto,
            [(LVL2, 0), (AUTO2, 1 << 31)],
        ),
    ] {
        controller.set_level(event, level);
        let writes = writes.map(|(offset, value)| ("pmc", offset, value));
        assert_eq!(bus.take_writes(), writes, "{event:?} {level:?}");
    }

    controller.set_enabled(WakeEvent::ButtonHome, true);
    controller.set_enabled(WakeEvent::PexWakeN, true);
    controller.set_enabled(WakeEvent::ButtonHome, false);
    controller.set_enabled(WakeEvent::AlsProxInt, true);
    let writes = [(0xC, 1 << 28), (0xC, 1 << 28 | 1), (0xC, 1), (0x160, 1)];
    let writes = writes.map(|(offset, value)| ("pmc", offset, value));
    assert_eq!(bus.take_writes(), writes);
}
