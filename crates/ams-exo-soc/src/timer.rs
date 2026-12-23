// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_reg::{Register, Registers};
use ams_tegra::timer as regs;
use ams_util::Timer;

const TIMERUS_CNTR_1US: Register<regs::Timer> = Register::new(0x010);

const TIMER5: Register<regs::Timer> = Register::new(0x060);
const TIMER_SIZE: usize = 0x8;
const TIMER_START_PERIODIC: u32 = 0xC000_0000;

const WATCHDOG0_CONFIG: Register<regs::Timer> = Register::new(0x100);
const WATCHDOG_SIZE: usize = 0x20;
const WATCHDOG_COMMAND: usize = 0x8;
const WATCHDOG_UNLOCK: usize = 0xC;

const WATCHDOG_COMMAND_START_COUNTER: u32 = 1 << 0;
const WATCHDOG_COMMAND_DISABLE_COUNTER: u32 = 1 << 1;
const WATCHDOG_UNLOCK_PATTERN: u32 = 0xC45A;
/// Resets the SoC the first time that timer 5 expires.
const WATCHDOG_CONFIG_RESET_ON_TIMER5: u32 = 0x8015;

/// A watchdog and the timer that upstream uses with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Watchdog {
    Cpu0,
    Cpu1,
    Cpu2,
    Cpu3,
    Bpmp,
}

/// The microsecond counter and the watchdogs.
#[derive(Debug)]
pub struct SystemTimer<R> {
    registers: R,
}

impl<R: Registers<regs::Timer>> SystemTimer<R> {
    pub const fn new(registers: R) -> Self {
        Self { registers }
    }

    /// Returns the block for the settings that do not belong to this driver.
    pub const fn registers(&self) -> &R {
        &self.registers
    }

    /// Makes a watchdog reset the SoC as soon as possible. That takes a moment.
    pub fn start_reset(&self, watchdog: Watchdog) {
        let index = watchdog as usize;
        let config = WATCHDOG0_CONFIG.add(index * WATCHDOG_SIZE);
        let command = config.add(WATCHDOG_COMMAND);

        self.registers
            .write(config.add(WATCHDOG_UNLOCK), WATCHDOG_UNLOCK_PATTERN);
        self.registers
            .write(command, WATCHDOG_COMMAND_DISABLE_COUNTER);
        self.registers
            .write(TIMER5.add(index * TIMER_SIZE), TIMER_START_PERIODIC);
        self.registers
            .write(config, WATCHDOG_CONFIG_RESET_ON_TIMER5 + index as u32);
        self.registers
            .write(command, WATCHDOG_COMMAND_START_COUNTER);
    }

    #[doc(alias = "Reboot")]
    pub fn reboot(&self, watchdog: Watchdog) -> ! {
        self.start_reset(watchdog);
        loop {
            core::hint::spin_loop();
        }
    }
}

impl<R: Registers<regs::Timer>> Timer for SystemTimer<R> {
    fn now_us(&self) -> u32 {
        self.registers.read(TIMERUS_CNTR_1US)
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::Bus;

    use super::*;

    #[test]
    fn resets_like_upstream() {
        let bus = Bus::new();
        let timer = SystemTimer::new(bus.block("timer"));

        timer.start_reset(Watchdog::Bpmp);
        let expected = [
            (0x18C, 0xC45A),
            (0x188, 2),
            (0x080, 0xC000_0000),
            (0x180, 0x8019),
            (0x188, 1),
        ];
        assert_eq!(
            bus.take_writes(),
            expected.map(|(offset, value)| ("timer", offset, value))
        );

        timer.start_reset(Watchdog::Cpu3);
        let expected = [
            (0x16C, 0xC45A),
            (0x168, 2),
            (0x078, 0xC000_0000),
            (0x160, 0x8018),
            (0x168, 1),
        ];
        assert_eq!(
            bus.take_writes(),
            expected.map(|(offset, value)| ("timer", offset, value))
        );
    }

    #[test]
    fn reads_the_counter() {
        let registers = Bus::new().block("timer");
        registers.script(TIMERUS_CNTR_1US, [5, 6, 15, 16]);
        let timer = SystemTimer::new(registers.clone());
        timer.wait_us(10);
        assert_eq!(timer.now_us(), 0);
    }
}
