// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern::simulation::{self, memory_controller::losses};
use ams_kern_arch::{monitor, timer};
use ams_results::svc;
use ams_svc::SvcId;

use super::*;

#[test]
fn time_passes() {
    let kernel = Kernel::new();
    kernel.simulation.base.advance(1 << 32);
    for flags in [BITS_64, BITS_32] {
        kernel.run(flags, move || {
            let [low, high, ..] = supervisor_call(SvcId::GetSystemTick as u8, [0; 8]);
            let tick = if flags == BITS_64 {
                low
            } else {
                assert!(low < 1 << 32);
                high << 32 | low
            };
            assert_eq!(tick, timer::tick() as u64);
        });
    }
}

const POWER_MANAGEMENT: u64 = 0x7000_E400;

/// A secure monitor for numbers that are not random, and one register with 0xA0.
fn answer(_: u16, registers: &mut [u64; 8]) {
    const GENERATE_RANDOM_BYTES: u64 = 0xC300_0005;
    const READ_WRITE_REGISTER: u64 = 0xC300_0008;
    const REGISTER: u64 = POWER_MANAGEMENT + 4;
    *registers = match *registers {
        [GENERATE_RANDOM_BYTES, ..] => [0, 1, 2, 3, 4, 5, 6, 7],
        [READ_WRITE_REGISTER, REGISTER, mask, value, ..] => {
            [0, 0xA0 & !mask | value & mask, 0, 0, 0, 0, 0, 0]
        }
        _ => [1, 0, 0, 0, 0, 0, 0, 0],
    };
}

#[test]
fn processes_change_few_registers_of_devices() {
    const MEMORY_CONTROLLER: u64 = 0x7001_9000;
    let kernel = Kernel::new();
    monitor::set_handler(answer);
    kernel.run(BITS_64, || {
        let id = SvcId::ReadWriteRegister;
        assert_errors(
            id,
            &[
                (&[0, 0x8000_0000, 0, 0], svc::INVALID_ADDRESS),
                (&[0, POWER_MANAGEMENT + 2, 0, 0], svc::INVALID_ADDRESS),
                (&[0, MEMORY_CONTROLLER + 0x10, 0, 0], svc::INVALID_ADDRESS),
                // The monitor refuses this one.
                (&[0, POWER_MANAGEMENT, 0, 0], svc::INVALID_ADDRESS),
            ],
        );
        let arguments = [0, POWER_MANAGEMENT + 4, 0x0F, 0x55];
        assert_eq!(call(id, &arguments).unwrap()[0], 0xA5);
    });
    monitor::set_handler(simulation::answer);
}

#[test]
fn only_processes_with_64_bits_call_the_monitor() {
    fn answer(_: u16, registers: &mut [u64; 8]) {
        *registers = registers.map(|value| value + 1);
    }
    const FIRST_IS_ADDRESS: u64 = 1 << 9;
    let kernel = Kernel::new();
    monitor::set_handler(answer);
    let id = SvcId::CallSecureMonitor as u8;
    kernel.run(BITS_64, move || {
        let result = supervisor_call(id, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(result, [2, 3, 4, 5, 6, 7, 8, 9]);
        let result = supervisor_call(id, [FIRST_IS_ADDRESS, UNMAPPED, 3, 0, 0, 0, 0, 0]);
        assert_eq!(result[1..3], [1, 4]);
    });
    kernel.run(BITS_32, move || {
        let result = supervisor_call(id, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(result, [0; 8]);
    });
    monitor::set_handler(simulation::answer);
}

#[test]
fn texts_for_debuggers_are_checked() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::OutputDebugString;
        assert_errors(
            id,
            &[
                (&[TOO_HIGH, 1], svc::INVALID_POINTER),
                (&[TOO_HIGH - 1, 2], svc::INVALID_POINTER),
                (&[u64::MAX, 2], svc::INVALID_POINTER),
                (&[1, u64::MAX], svc::INVALID_POINTER),
            ],
        );
        call(id, &[TOO_HIGH, 0]).unwrap();
        call(id, &[TOO_HIGH - 1, 1]).unwrap();
    });
}

#[test]
fn calls_for_debug_kernels_do_nothing() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let registers = [1, 2, 3, 4, 5, 6, 7, 8];
        for id in [SvcId::KernelDebug, SvcId::ChangeKernelTraceState] {
            assert_eq!(supervisor_call(id as u8, registers), [0; 8]);
        }
    });
}

#[test]
fn caches_are_flushed() {
    const DATA: u64 = 0x6050_0000;
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::FlushDataCache;
        assert_errors(
            id,
            &[
                (&[TOO_HIGH, 1], svc::INVALID_CURRENT_MEMORY),
                (&[DATA, u64::MAX], svc::INVALID_CURRENT_MEMORY),
            ],
        );
        call(id, &[TOO_HIGH, 0]).unwrap();
        call(id, &[DATA + 1, 0xFFF]).unwrap();
    });
}

#[test]
fn flushing_everything_takes_a_millisecond() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let start = timer::tick();
        let clock = std::thread::spawn(move || {
            for ticks in 1..=19_200 {
                timer::advance_to(start + ticks);
            }
        });
        supervisor_call(SvcId::FlushEntireDataCache as u8, [0; 8]);
        assert_eq!(timer::tick(), start + 19_200);
        clock.join().unwrap();
    });
}

#[test]
fn processes_turn_the_console_off() {
    let kernel = Kernel::new();
    for flags in [BITS_64, BITS_32] {
        let count = losses();
        kernel.run(flags, || {
            supervisor_call(SvcId::SleepSystem as u8, [0; 8]);
        });
        assert_eq!(losses(), count + 1);
    }
}
