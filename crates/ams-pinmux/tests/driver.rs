// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The accesses of the driver to fake registers.
//!
//! The expected sums come from the code and the tables of upstream.

use ams_exo_mock::{Block, Bus};
use ams_pinmux::Driver;
use ams_reg::Register;
use ams_smc::HardwareType;
use ams_tegra::pinmux::{AUX_LOCK, AUX_SDMMC1_CLK, AUX_UART2_CTS, AUX_UART2_TX, Pinmux};

fn setup(value: impl Fn(u32) -> u32) -> (Bus, Block<Pinmux>) {
    let bus = Bus::new();
    let registers = bus.block("pinmux");
    for index in 0..0x1000 {
        registers.preset(Register::<_, u32>::new(index as usize * 4), value(index));
    }
    (bus, registers)
}

/// The number of writes since the last call and a hash over their offsets and values.
fn sum(bus: &Bus) -> (usize, u32) {
    let writes = bus.take_writes();
    let hash = writes
        .iter()
        .flat_map(|(_, offset, value)| [*offset as u32, *value])
        .fold(0x811C_9DC5_u32, |hash, word| {
            (hash ^ word).wrapping_mul(0x0100_0193)
        });
    (writes.len(), hash)
}

#[test]
fn initial_config_matches_upstream() {
    // The pads and the drive pads, from registers with mixed content and with all bits but the lock.
    let expected = [
        (
            HardwareType::ICOSA,
            0,
            [(81, 0xBD52_48C2), (47, 0xFEE0_91BE)],
            [(161, 0x633C_0A43), (47, 0xF01B_A8FC)],
        ),
        (
            HardwareType::HOAG,
            1,
            [(93, 0xEE2A_DF6F), (47, 0x4E5E_F1BE)],
            [(186, 0x79F3_8A4D), (47, 0x974E_28FC)],
        ),
        (
            HardwareType::IOWA,
            2,
            [(92, 0x8853_5A25), (47, 0xFEE0_91BE)],
            [(186, 0xF9E2_8D97), (47, 0xF01B_A8FC)],
        ),
        (
            HardwareType::CALCIO,
            3,
            [(91, 0xE156_E50C), (47, 0xFEE0_91BE)],
            [(184, 0x0A5E_94B3), (47, 0xF01B_A8FC)],
        ),
        (
            HardwareType::AULA,
            0,
            [(91, 0x58A9_F126), (47, 0xFEE0_91BE)],
            [(184, 0x59BA_FFFE), (47, 0xF01B_A8FC)],
        ),
    ];
    for (hardware_type, log_port, mixed, unlocked) in expected {
        let run = |value: fn(u32) -> u32, start| {
            let (bus, registers) = setup(value);
            let driver = Driver::new(registers);
            assert_eq!(sum(&bus), (175, start));
            driver.set_initial_config(hardware_type, log_port);
            let pads = sum(&bus);
            driver.set_initial_drive_pad_config(hardware_type);
            [pads, sum(&bus)]
        };
        let result = run(|index| index.wrapping_mul(0x9E37_79B1), 0x723A_1F5F);
        assert_eq!(result, mixed, "{hardware_type:?}");
        let result = run(|_| !AUX_LOCK.mask(), 0xD6BE_6550);
        assert_eq!(result, unlocked, "{hardware_type:?}");
    }
}

#[test]
fn start_unparks_pads() {
    let (_, registers) = setup(|_| u32::MAX);
    Driver::new(registers.clone());
    assert_eq!(registers.peek(AUX_SDMMC1_CLK), 0xFFFF_FFDF);
}

#[test]
fn locked_pads_stay_the_same() {
    let (bus, registers) = setup(|_| AUX_LOCK.mask());
    let driver = Driver::new(registers);
    bus.take();
    driver.set_initial_config(HardwareType::IOWA, 1);
    assert!(bus.take_writes().is_empty());
}

#[test]
fn log_port_sets_up_its_uart() {
    let (_, registers) = setup(|_| 0x1F);
    let driver = Driver::new(registers.clone());
    driver.set_initial_config(HardwareType::ICOSA, 1);
    assert_eq!(registers.peek(AUX_UART2_TX) & 0x5F, 0);
    assert_eq!(registers.peek(AUX_UART2_CTS) & 0x5F, 0x50);
}

#[test]
#[should_panic(expected = "no pads")]
fn unknown_model_has_no_config() {
    let (_, registers) = setup(|_| 0);
    Driver::new(registers).set_initial_config(HardwareType::COPPER, 0);
}
