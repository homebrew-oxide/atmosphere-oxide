// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Clock and reset of the controllers.

use ams_reg::{FieldSet, Register, Registers};
use ams_tegra::clkrst::{self, ClkRst, Device};
use ams_tegra::{Power, Switch};

use crate::timeout::Timeout;
use crate::{Environment, Instance, Location};

const CLOCK_RESET: Location<ClkRst> = Location::new(0x6000_6000);

/// The value of `PLLC4_BASE` for 998.4 MHz.
const PLLC4_BASE: u32 = 0x5800_6804;

const fn device(instance: Instance) -> Device {
    match instance {
        Instance::Sdmmc1 => Device::SDMMC1,
        Instance::Sdmmc2 => Device::SDMMC2,
        Instance::Sdmmc4 => Device::SDMMC4,
    }
}

const fn clock_source(instance: Instance) -> Register<ClkRst> {
    match instance {
        Instance::Sdmmc1 => clkrst::CLK_SOURCE_SDMMC1,
        Instance::Sdmmc2 => clkrst::CLK_SOURCE_SDMMC2,
        Instance::Sdmmc4 => clkrst::CLK_SOURCE_SDMMC4,
    }
}

/// Clock and reset of one controller.
#[derive(Debug)]
pub struct ClockReset {
    instance: Instance,
    target_khz: u32,
    actual_khz: u32,
}

impl ClockReset {
    pub const fn new(instance: Instance) -> Self {
        Self {
            instance,
            target_khz: 0,
            actual_khz: 0,
        }
    }

    /// Sets up the clocks that all controllers share.
    ///
    /// Do not call this for two controllers at the same time.
    ///
    /// # Panics
    ///
    /// Panics if PLLC4 does not lock.
    pub fn initialize<E: Environment>(&mut self, environment: &E) {
        self.target_khz = 0;
        self.actual_khz = 0;

        let registers = environment.registers(CLOCK_RESET);
        if E::SET_PLLC4_BASE {
            initialize_pllc4(environment, &registers);
        }
        initialize_legacy_tm_clock(&registers);
    }

    /// Returns whether the controller is out of reset and has a clock.
    pub fn is_available<E: Environment>(&self, environment: &E) -> bool {
        let registers = environment.registers(CLOCK_RESET);
        let device = device(self.instance);
        registers.has(device.bank().reset(), device.value(Switch::Disable))
            && self.is_clock_enabled(&registers)
    }

    /// Changes the frequency and returns the one that is really used, which is
    /// a bit lower.
    #[doc(alias = "SetClockFrequencyKHz")]
    pub fn set_frequency_khz<E: Environment>(&mut self, environment: &E, target_khz: u32) -> u32 {
        if target_khz == self.target_khz {
            return self.actual_khz;
        }

        let registers = environment.registers(CLOCK_RESET);
        let was_enabled = self.is_clock_enabled(&registers);
        if was_enabled {
            self.disable_clock(&registers);
        }
        self.set_source::<E>(&registers, target_khz);
        if was_enabled {
            self.enable_clock(&registers);
        }
        self.read_back(&registers);
        self.actual_khz
    }

    pub fn assert_reset<E: Environment>(&self, environment: &E) {
        let registers = environment.registers(CLOCK_RESET);
        self.set_reset(&registers);
        self.disable_clock(&registers);
        self.read_back(&registers);
    }

    pub fn release_reset<E: Environment>(&mut self, environment: &E, target_khz: u32) {
        let registers = environment.registers(CLOCK_RESET);
        if self.is_clock_enabled(&registers) {
            self.disable_clock(&registers);
        }
        self.set_reset(&registers);
        self.set_source::<E>(&registers, target_khz);
        self.enable_clock(&registers);
        self.read_back(&registers);

        // The reset needs 100 clocks.
        environment.wait_us((1000 * 100u32).div_ceil(self.actual_khz));

        let device = device(self.instance);
        registers.write_fields(device.bank().reset_clear(), device.value(Switch::Enable));
        self.read_back(&registers);
    }

    fn is_clock_enabled(&self, registers: &impl Registers<ClkRst>) -> bool {
        let device = device(self.instance);
        registers.has(device.bank().clock(), device.value(Switch::Enable))
    }

    fn enable_clock(&self, registers: &impl Registers<ClkRst>) {
        let device = device(self.instance);
        registers.write_fields(device.bank().clock_set(), device.value(Switch::Enable));
    }

    fn disable_clock(&self, registers: &impl Registers<ClkRst>) {
        let device = device(self.instance);
        registers.write_fields(device.bank().clock_clear(), device.value(Switch::Enable));
    }

    fn set_reset(&self, registers: &impl Registers<ClkRst>) {
        let device = device(self.instance);
        registers.write_fields(device.bank().reset_set(), device.value(Switch::Enable));
    }

    /// Makes sure that earlier writes took effect.
    fn read_back(&self, registers: &impl Registers<ClkRst>) {
        registers.read(device(self.instance).bank().reset());
    }

    fn set_source<E: Environment>(&mut self, registers: &impl Registers<ClkRst>, target_khz: u32) {
        use clkrst::{
            CLK_SOURCE_SDMMC24_SDMMC24_CLK_SRC as SOURCE_24,
            CLK_SOURCE_SDMMCX_SDMMCX_CLK_SRC as SOURCE, ClkSourceSdmmcxClkSrc as Source,
            Sdmmc24ClockSource,
        };

        let pllp = SOURCE.value(Source::PllpOut0);
        let pllc4 = SOURCE.value(Source::Pllc4Out2);
        let (actual_khz, source, divisor): (u32, FieldSet<ClkRst>, u32) = match target_khz {
            25_000 => (24_728, pllp, 31),
            26_000 => (25_500, pllp, 30),
            40_800 => (40_800, pllp, 18),
            50_000 => (48_000, pllp, 15),
            52_000 => (51_000, pllp, 14),
            100_000 if E::SET_PLLC4_BASE => (99_840, pllc4, 2),
            100_000 => (90_667, pllp, 7),
            200_000 if E::SET_PLLC4_BASE => {
                let source = match self.instance {
                    Instance::Sdmmc2 | Instance::Sdmmc4 => {
                        SOURCE_24.value(Sdmmc24ClockSource::Pllc4Out2Lj)
                    }
                    Instance::Sdmmc1 => pllc4,
                };
                (199_680, source, 0)
            }
            200_000 => (163_200, pllp, 3),
            208_000 => (204_000, pllp, 2),
            _ => panic!("no clock source for {target_khz} kHz"),
        };

        self.target_khz = target_khz;
        self.actual_khz = actual_khz;
        registers.write(clock_source(self.instance), source.bits() | divisor);
    }
}

fn initialize_pllc4(environment: &impl Environment, registers: &impl Registers<ClkRst>) {
    use clkrst::{
        PLLC4_BASE as BASE, PLLC4_BASE_PLLC4_ENABLE as ENABLE, PLLC4_BASE_PLLC4_IDDQ as IDDQ,
        PLLC4_BASE_PLLC4_LOCK as LOCK, Pllc4BasePllc4Lock,
    };

    if registers.read(BASE) == PLLC4_BASE {
        return;
    }

    if registers.has(BASE, ENABLE.value(Switch::Enable)) {
        registers.modify(BASE, ENABLE.value(Switch::Disable));
    }

    registers.modify(BASE, IDDQ.value(Power::Off));
    registers.read(BASE);
    environment.wait_us(5);

    registers.write(BASE, PLLC4_BASE & !(ENABLE.mask() | IDDQ.mask()));
    registers.modify(BASE, ENABLE.value(Switch::Enable));
    registers.read(BASE);

    let mut timeout = Timeout::new(environment, 1000);
    while registers.has(BASE, LOCK.value(Pllc4BasePllc4Lock::NotLock)) {
        assert!(timeout.update(environment), "PLLC4 does not lock");
    }
}

/// Runs the clock for data timeouts at 12 MHz.
fn initialize_legacy_tm_clock(registers: &impl Registers<ClkRst>) {
    use clkrst::{
        CLK_SOURCE_LEGACY_TM_CLK_DIVISOR as DIVISOR, CLK_SOURCE_LEGACY_TM_CLK_SRC as SOURCE,
        CLK_SOURCE_SDMMC_LEGACY_TM, ClkSourceLegacyTmClkSrc,
    };

    registers.write_fields(
        CLK_SOURCE_SDMMC_LEGACY_TM,
        SOURCE.value(ClkSourceLegacyTmClkSrc::PllpOut0) | DIVISOR.value(66),
    );
    let device = Device::LEGACY_TM;
    registers.write_fields(device.bank().clock_set(), device.value(Switch::Enable));
}
