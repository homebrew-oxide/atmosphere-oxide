// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The last steps before the console sleeps.
//!
//! The boot processor runs them from IRAM after all cores of the main processor
//! are off. They turn off the power of the main processor, let the memory keep
//! its content on its own, and then turn off nearly everything else.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod dram;

use core::fmt;
use core::hint::black_box;

use ams_exo_soc::fuse::Fuses;
use ams_exo_soc::fuse::registers::Fuse;
use ams_exo_soc::i2c::I2cController;
use ams_exo_soc::pmic::Pmic;
use ams_reg::{Block, FieldSet, Register, Registers};
use ams_tegra::avp_cache::{self, AvpCache};
use ams_tegra::emc::Emc;
use ams_tegra::i2c::I2c;
use ams_tegra::ictlr::{self, Ictlr};
use ams_tegra::pmc::{self, Pmc};
use ams_tegra::{Power, Switch};
use ams_util::Timer;

/// The boot processor.
pub trait Platform {
    type Io<B: Block>: Registers<B>;
    type Timer: Timer;
}

pub struct Devices<P: Platform> {
    pub timer: P::Timer,
    pub cache: P::Io<AvpCache>,
    pub power: P::Io<Pmc>,
    pub fuses: Fuses<P::Io<Fuse>>,
    pub i2c5: I2cController<P::Io<I2c>, P::Timer>,
    pub interrupts: [P::Io<Ictlr>; 6],
    /// Writes to it go to both memory controllers.
    pub emc: P::Io<Emc>,
    pub emc_channels: [P::Io<Emc>; 2],
}

impl<P: Platform> fmt::Debug for Devices<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Devices").finish_non_exhaustive()
    }
}

impl<P: Platform> Devices<P> {
    /// Starts the sleep. The power goes off shortly after this returns, and the
    /// boot processor must do nothing until then.
    ///
    /// # Panics
    ///
    /// Panics if the memory is not of the only type that the console has.
    #[doc(alias = "EnterSc7")]
    pub fn enter_sleep(&self) {
        self.cache.modify(
            avp_cache::CONFIG,
            avp_cache::CONFIG_DISABLE_WB.value(true) | avp_cache::CONFIG_DISABLE_RB.value(true),
        );
        self.disable_main_processor();
        for controller in &self.interrupts {
            controller.write(ictlr::COP_IER_CLR, u32::MAX);
        }

        self.save_frequency_set_point();
        self.enable_self_refresh();
        self.enable_refresh_of_all_segments();
        self.power_down_memory_pads();

        self.power
            .modify(pmc::DPD_SAMPLE, pmc::DPD_SAMPLE_ON.value(Switch::Enable));
        self.power.read(pmc::DPD_SAMPLE);
        spin(0x128);
        self.power
            .modify(pmc::DPD_ENABLE, pmc::DPD_ENABLE_ON.value(Switch::Enable));
    }

    /// Turns off the power of the main processor when it does not use it
    /// anymore.
    #[doc(alias = "DisableCrail")]
    fn disable_main_processor(&self) {
        wait_for(
            &self.power,
            pmc::PWRGATE_STATUS,
            pmc::PWRGATE_STATUS_CRAIL.value(Power::Off),
        );
        self.power
            .modify(pmc::SET_SW_CLAMP, pmc::SET_SW_CLAMP_CRAIL.value(1));
        wait_for(
            &self.power,
            pmc::CLAMP_STATUS,
            pmc::CLAMP_STATUS_CRAIL.value(Switch::Enable),
        );
        spin(10);

        self.i2c5.initialize();
        Pmic::new(&self.i2c5).disable_vdd_cpu(self.fuses.regulator());
        self.timer.wait_us(700);
    }
}

/// Resets the console. The program does this if it cannot go on.
#[doc(alias = "ExceptionHandler")]
pub fn reset(power: &impl Registers<Pmc>) {
    power.write_fields(pmc::CNTRL, pmc::CNTRL_MAIN_RESET.value(Switch::Enable));
}

fn wait_for<B: Block>(registers: &impl Registers<B>, register: Register<B>, value: FieldSet<B>) {
    while !registers.has(register, value) {}
}

/// Waits for a few cycles of the processor each time.
#[doc(alias = "SpinLoop")]
fn spin(count: u32) {
    for step in 0..count {
        black_box(step);
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::{Bus, Clock, Event};
    use ams_exo_soc::fuse::registers::RESERVED_ODM_0;
    use ams_tegra::emc;

    use super::*;

    const ICOSA: u32 = 1 << 2;
    const IOWA: u32 = 1 << 16;

    struct Mock;

    impl Platform for Mock {
        type Io<B: Block> = ams_exo_mock::Block<B>;
        type Timer = Clock;
    }

    /// Creates a console with dual channel memory, which is in the state before
    /// the sleep.
    fn devices(bus: &Bus) -> Devices<Mock> {
        let fuses = bus.block("fuse");
        fuses.preset(RESERVED_ODM_0.add(16), ICOSA);
        let devices = Devices::<Mock> {
            timer: bus.timer(),
            cache: bus.block("cache"),
            power: bus.block("pmc"),
            fuses: Fuses::new(fuses),
            i2c5: I2cController::new(bus.block("i2c"), bus.timer()),
            interrupts: ["ic0", "ic1", "ic2", "ic3", "ic4", "ic5"].map(|name| bus.block(name)),
            emc: bus.block("emc"),
            emc_channels: [bus.block("emc0"), bus.block("emc1")],
        };
        devices.power.preset(pmc::CLAMP_STATUS, 1);
        devices.power.preset(pmc::IO_DPD4_STATUS, 0x0FFF_1FFF);
        devices.emc.preset(emc::FBIO_CFG5, 1);
        devices.emc.preset(emc::FBIO_CFG7, 0b110);
        devices.emc.preset(emc::MRW3, 0xFFFF_FF9F);
        devices
            .emc
            .preset(emc::PMC_SCRATCH3, 0x4000_0000 | 0xF_1234);
        for channel in &devices.emc_channels {
            channel.preset(emc::EMC_STATUS, 0x304);
        }
        devices
    }

    fn writes(bus: &Bus, block: &str) -> Vec<(usize, u32)> {
        let writes = bus.take_writes().into_iter();
        writes
            .filter(|write| write.0 == block)
            .map(|write| (write.1, write.2))
            .collect()
    }

    #[test]
    fn saves_the_frequency_set_point() {
        let bus = Bus::new();
        let devices = devices(&bus);
        devices.power.preset(pmc::SCRATCH18, 0xFFFF_FFFF);
        devices.power.preset(pmc::SCRATCH13, 0xFFFF_FFFF);
        devices.save_frequency_set_point();
        assert_eq!(
            writes(&bus, "pmc"),
            [(0x98, 0xFFFF_FFBF), (0x80, 0x8080), (0x84, 0xFFFF_BFBF)]
        );
    }

    #[test]
    fn lets_the_memory_refresh_itself() {
        let bus = Bus::new();
        let devices = devices(&bus);
        devices.emc.preset(emc::ADR_CFG, 1);
        devices.emc.preset(emc::CFG_DIG_DLL, 0x1000_00F1);
        devices.emc_channels[0].script(emc::CFG_DIG_DLL, [1, 1]);
        // First with an open transaction, then with only one device ready.
        devices.emc_channels[1].script(emc::EMC_STATUS, [0, 4, 0x104]);
        devices.enable_self_refresh();
        devices.enable_refresh_of_all_segments();
        assert_eq!(
            bus.take(),
            [
                Event::Write("emc", 0x00C, 0),
                Event::Write("emc", 0x028, 1),
                Event::Wait(5),
                Event::Write("emc", 0x2E0, 0),
                Event::Write("emc", 0x2A4, 0x600),
                Event::Write("emc", 0x2BC, 0x1000_00F0),
                Event::Write("emc", 0x028, 1),
                Event::Write("emc", 0x2B0, 0b11),
                Event::Write("emc", 0x0E0, 1),
                Event::Write("emc", 0x0E8, 0x8811_0000),
                Event::Write("emc", 0x0E8, 0x4811_0000),
            ]
        );
    }

    #[test]
    fn turns_everything_off() {
        for (odm_word4, pads3) in [(ICOSA, 0x0FFF_FFFF), (IOWA, 0x0FFF_9FFF)] {
            let bus = Bus::new();
            let mut devices = devices(&bus);
            let fuses = bus.block("fuse");
            fuses.preset(RESERVED_ODM_0.add(16), odm_word4);
            devices.fuses = Fuses::new(fuses);
            devices.power.preset(pmc::IO_DPD3_STATUS, pads3);
            devices.power.script(pmc::PWRGATE_STATUS, [1, 1]);
            devices.power.script(pmc::CLAMP_STATUS, [0]);
            devices.enter_sleep();
            let events = bus.take();
            let first = [
                Event::Write("cache", 0, 0xC00),
                Event::Write("pmc", 0x47C, 1),
            ];
            assert_eq!(events[..2], first);
            assert!(events.contains(&Event::Wait(700)));
            let position = |event| events.iter().position(|other| *other == event).unwrap();
            assert!(position(Event::Wait(700)) < position(Event::Write("ic0", 0x38, u32::MAX)));
            let last = [
                Event::Write("pmc", 0x4E4, 0x7_1234),
                Event::Write("pmc", 0x2C8, 0x7FFF_0000),
                Event::Write("pmc", 0x45C, 0x8FFF_FFFF),
                Event::Write("pmc", 0x464, 0x8FFF_FFFF),
                Event::Write("pmc", 0x020, 1),
                Event::Write("pmc", 0x024, 1),
            ];
            assert_eq!(events[events.len() - 6..], last);
        }
    }

    #[test]
    fn resets_after_errors() {
        let bus = Bus::new();
        reset(&bus.block("pmc"));
        assert_eq!(bus.take_writes(), [("pmc", 0, 0x10)]);
    }
}
