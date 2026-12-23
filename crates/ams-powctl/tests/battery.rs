// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The accesses to a model of the fuel gauge. The numbers are from upstream's code.

mod chip;

use ams_powctl::Battery;
use ams_results::i2c;
use ams_svc_user::simulation;
use ams_util::TimeSpan;
use chip::Chip;

/// Returns the FNV-1a hash of the written addresses and values.
fn hash(writes: &[(u8, u16)]) -> u32 {
    let bytes = writes.iter().flat_map(|(address, value)| {
        let [low, high] = value.to_le_bytes();
        [*address, low, high]
    });
    bytes.fold(0x811C_9DC5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

#[test]
fn a_chip_without_power_before_gets_the_parameters_of_the_battery() {
    const EXPECTED: [(u8, u8, u32); 9] = [
        (0, 0, 0xC7EB_300C),
        (0, b'A', 0xC7EB_300C),
        (0, b'M', 0x0FFF_1934),
        (0, b'R', 0x2B7F_2383),
        (1, b'A', 0xCA0B_1C0B),
        (1, b'R', 0xCA0B_1C0B),
        (2, b'A', 0x6AA7_9C85),
        (2, b'M', 0xC610_A015),
        (2, b'R', 0xC983_DF50),
    ];
    for (version, maker, expected) in EXPECTED {
        simulation::run(|| {
            // Upstream's program filled the registers with 0xFFFF for version 0.
            let chip = Chip::new(u32::from(version) + 1, 0xFFFF, true);
            chip.preset(0, 2);
            if version == 0 {
                (0..=0xFF).for_each(|address| chip.preset(address, 0xFFFF));
            }
            let vendor = [b'A', b'B', b'C', b'D', b'E', b'F', b'G', maker];
            Battery::new(&chip, &vendor, version).unwrap();
            let writes = chip.take_writes();
            assert_eq!(writes.len(), 88);
            assert_eq!(hash(&writes), expected, "{version} {maker}");
            assert_eq!(simulation::now(), TimeSpan::from_millis(904));
        });
    }
}

#[test]
fn a_model_that_stays_visible_ends_the_configuration() {
    simulation::run(|| {
        let chip = Chip::new(2, 0xFFFF, false);
        chip.preset(0, 2);
        Battery::new(&chip, &[], 1).unwrap();
        let writes = chip.take_writes();
        assert_eq!(writes.len(), 78);
        assert_eq!(hash(&writes), 0x398A_F3FC);
    });
}

#[test]
fn converts_what_the_chip_measured() {
    simulation::run(|| {
        let chip = Chip::new(2, 0xFFFF, true);
        let battery = Battery::new(&chip, &[], 0).unwrap();
        assert_eq!(chip.take_writes(), [(0x3F, 0xE000)]);
        assert_eq!(battery.charge_percentage(), Ok(51.40625));
        assert_eq!(battery.voltage_fuel_gauge_percentage(), Ok(8.863_281));
        assert_eq!(battery.full_capacity(), Ok(16307));
        assert_eq!(battery.remaining_capacity(), Ok(6268));
        assert_eq!(battery.average_current(), Ok(-5540));
        assert_eq!(battery.current(), Ok(-4759));
        assert_eq!(battery.needs_to_restore_parameters(), Ok(false));
        assert_eq!(battery.is_i2c_shutdown_enabled(), Ok(false));
        assert_eq!(battery.is_present(), Ok(true));
        assert_eq!(battery.cycles(), Ok(61275));
        assert_eq!(battery.age(), Ok(17.308_594));
        assert_eq!(battery.temperature(), Ok(239.210_94));
        assert_eq!(battery.maximum_temperature(), Ok(137.0));
        assert_eq!(battery.v_cell(), Ok(4101));
        assert_eq!(battery.average_v_cell(), Ok(3430));
        let time = TimeSpan::from_nanos(1_440_153_600_000);
        assert_eq!(battery.average_v_cell_time(), Ok(time));
        assert_eq!(battery.open_circuit_voltage(), Ok(2905));
        assert_eq!(chip.take_writes(), []);
    });
}

#[test]
fn sets_when_the_chip_reports_something() {
    simulation::run(|| {
        let chip = Chip::new(2, 0xFFFF, true);
        let battery = Battery::new(&chip, &[], 0).unwrap();
        chip.take_writes();
        battery.set_charge_percentage_minimum_alert(-20.5).unwrap();
        battery.set_charge_percentage_maximum_alert(-20.5).unwrap();
        battery
            .set_voltage_fuel_gauge_percentage_minimum_alert(-20.5)
            .unwrap();
        battery.set_full_charge_threshold(-20.5).unwrap();
        battery.set_temperature_minimum_alert(-20.5).unwrap();
        battery.set_temperature_maximum_alert(-20.5).unwrap();
        let expected = [
            (0x2B, 0x45C0),
            (0x03, 0x99EC),
            (0x2B, 0x45C0),
            (0x03, 0xECEC),
            (0x2B, 0x45C3),
            (0x03, 0xECEC),
            (0x13, 0xEB80),
            (0x02, 0xBBEC),
            (0x02, 0xECEC),
        ];
        assert_eq!(chip.take_writes(), expected);
    });
}

#[test]
fn restores_what_the_chip_knew() {
    simulation::run(|| {
        let chip = Chip::new(3, 0xFFFF, true);
        let battery = Battery::new(&chip, &[], 0).unwrap();
        battery.reset_cycles().unwrap();
        assert_eq!(chip.take_writes(), [(0x3F, 0xE000), (0x17, 0x60)]);

        let mut state = battery.internal_state().unwrap();
        assert_eq!(state.tempco, 0x1C92);
        assert_eq!(state.cycles, 0x60);
        state.cycles = 0x180;
        state.rcomp0 ^= 0x55;
        battery.set_internal_state(&state).unwrap();
        let expected = [
            (0x38, 0xCFED),
            (0x39, 0x1C92),
            (0x23, 0x81D3),
            (0x36, 0x3604),
            (0x12, 0x6756),
            (0x22, 0x34F9),
            (0x32, 0x029B),
            (0x42, 0xD03D),
            (0x0F, 0x8B6A),
            (0x10, 0xCDA2),
            (0x46, 0x0C80),
            (0x45, 0x081D),
            (0x17, 0x0180),
            (0x28, 0x2673),
        ];
        assert_eq!(chip.take_writes(), expected);
        assert_eq!(battery.internal_state(), Ok(state));
        assert_eq!(simulation::now(), TimeSpan::from_millis(2 * 350 + 14 * 3));
    });
}

#[test]
fn tries_again_for_ten_seconds() {
    simulation::run(|| {
        let chip = Chip::new(2, 0xFFFF, true);
        let battery = Battery::new(&chip, &[], 0).unwrap();
        // The configuration had two accesses, so the next one fails.
        chip.failing.set(Some(3));
        assert_eq!(battery.v_cell(), Ok(4101));
        assert_eq!(simulation::now(), TimeSpan::from_millis(20));

        chip.failing.set(Some(1));
        assert_eq!(battery.v_cell(), Err(i2c::NO_ACK));
        let waited = simulation::now() - TimeSpan::from_millis(20);
        assert_eq!(waited, TimeSpan::from_millis(9980));
    });
}
