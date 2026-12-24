// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The first steps after the console wakes up.
//!
//! The boot ROM starts this on the boot processor. It repairs what the boot ROM
//! leaves behind, turns the main processor on and gives the secure monitor its
//! memory back.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod cluster;
mod dram;
mod secure_monitor;
#[cfg(test)]
mod testing;

use core::fmt;

use ams_common::TargetFirmware;
use ams_exo_se::SecurityEngine;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_soc::DmaMemory;
use ams_exo_soc::clkrst::ClockController;
use ams_exo_soc::fuse::registers::Fuse;
use ams_exo_soc::fuse::{Fuses, SocType};
use ams_exo_soc::i2c::I2cController;
use ams_exo_soc::pmc::PowerController;
use ams_reg::{Block, FieldSet, Register, Registers};
use ams_tegra::apb_misc::{self, ApbMisc};
use ams_tegra::clkrst::{self, Bank, ClkRst, Device, SpareReg0ClkMDivisor};
use ams_tegra::emc::{self, Emc};
use ams_tegra::evp::{self, Evp};
use ams_tegra::flow_ctlr::FlowCtlr;
use ams_tegra::gpio::Gpio;
use ams_tegra::i2c::I2c;
use ams_tegra::mc::Mc;
use ams_tegra::mselect::Mselect;
use ams_tegra::pg_up::{self, PgUp};
use ams_tegra::pinmux::{self, Pinmux};
use ams_tegra::pmc::{self, Pmc};
use ams_tegra::sb::{self, Sb};
use ams_tegra::timer::{self, Timer as TimerBlock};
use ams_tegra::{InvertedSwitch, Switch};
use ams_util::{Timer, four_cc};

/// The boot processor.
pub trait Platform {
    type Io<B: Block>: Registers<B>;
    type Timer: Timer;
    type Memory: DmaMemory;
}

pub struct Devices<'a, P: Platform> {
    pub timer: P::Timer,
    /// Those behind `timer`.
    pub timer_registers: &'a P::Io<TimerBlock>,
    pub clocks: ClockController<P::Io<ClkRst>>,
    pub power: PowerController<P::Io<Pmc>>,
    pub fuses: Fuses<P::Io<Fuse>>,
    pub i2c5: I2cController<P::Io<I2c>, P::Timer>,
    pub engine: SecurityEngine<P::Io<SecurityEngineBlock>, P::Memory>,
    pub apb_misc: P::Io<ApbMisc>,
    pub pinmux: P::Io<Pinmux>,
    pub gpio: P::Io<Gpio>,
    pub flow: P::Io<FlowCtlr>,
    pub system: P::Io<Sb>,
    pub mselect: P::Io<Mselect>,
    pub memory_controller: P::Io<Mc>,
    pub emc: P::Io<Emc>,
    pub vectors: P::Io<Evp>,
    pub processor: P::Io<PgUp>,
    /// The memory of the monitor, which loses its content during the sleep.
    pub secure_memory: &'a mut [u8],
    /// Its encrypted copy in DRAM.
    pub encrypted_memory: &'a mut [u8],
}

impl<P: Platform> fmt::Debug for Devices<'_, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Devices").finish_non_exhaustive()
    }
}

/// The part of the firmware image that the boot loader changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub magic: u32,
    pub target_firmware: TargetFirmware,
}

impl Metadata {
    #[doc(alias = "Magic")]
    pub const MAGIC: u32 = four_cc(b"WBT0");
    /// Where the boot ROM puts it.
    #[doc(alias = "ExpectedMetadataAddress")]
    pub const ADDRESS: usize = 0x4001_0244;
}

/// The clocks that must run while the main processor is off.
const NEEDED_CLOCKS: [(Bank, u32); 7] = [
    (
        Bank::L,
        mask(&[Device::RTC, Device::TMR, Device::GPIO, Device::CACHE2]),
    ),
    (
        Bank::H,
        mask(&[Device::MEM, Device::PMC, Device::FUSE, Device::EMC]),
    ),
    (
        Bank::U,
        mask(&[
            Device::CSITE,
            Device::IRAMA,
            Device::IRAMB,
            Device::IRAMC,
            Device::IRAMD,
            Device::CRAM2,
        ]),
    ),
    (
        Bank::V,
        mask(&[
            Device::MSELECT,
            Device::SPDIF_DOUBLER,
            Device::TZRAM,
            Device::SE,
        ]),
    ),
    (
        Bank::W,
        mask(&[
            Device::PCIERX0,
            Device::PCIERX1,
            Device::PCIERX2,
            Device::PCIERX3,
            Device::PCIERX4,
            Device::PCIERX5,
            Device::ENTROPY,
        ]),
    ),
    (
        Bank::X,
        mask(&[
            Device::MC_CAPA,
            Device::MC_CBPA,
            Device::MC_CPU,
            Device::MC_BBC,
            Device::EMC_DLL,
            Device::GPU,
            Device::DBGAPB,
            Device::PLLG_REF,
        ]),
    ),
    (Bank::Y, mask(&[Device::MC_CCPA, Device::MC_CDPA])),
];

const fn mask(devices: &[Device]) -> u32 {
    let mut mask = 0;
    let mut index = 0;
    while index < devices.len() {
        mask |= devices[index].field().mask();
        index += 1;
    }
    mask
}

impl<P: Platform> Devices<'_, P> {
    /// Wakes the console up. The boot processor must do nothing after this.
    ///
    /// All exceptions of the boot processor go to `exception_handler`, which
    /// must reset the console.
    ///
    /// # Panics
    ///
    /// Panics if the firmware is not where it belongs, or if the state of the
    /// monitor has changed during the sleep.
    #[doc(alias = "Main")]
    pub fn wake_up(&mut self, metadata: Metadata, address: usize, exception_handler: u32) {
        for vector in 1..8 {
            self.vectors
                .write(evp::COP_RESET_VECTOR.add(vector * 4), exception_handler);
        }
        assert!(metadata.magic == Metadata::MAGIC, "invalid metadata");

        if metadata.target_firmware >= TargetFirmware::V4_0_0 {
            self.block_dram_access();
        }
        self.configure_debugging();

        assert!(address == Metadata::ADDRESS, "firmware is misplaced");
        assert!(
            self.processor.read(pg_up::TAG) == pg_up::TAG_PID_COP,
            "this is not the boot processor"
        );

        self.fuses
            .configure_bypass(&self.clocks, self.power.registers());
        self.configure_oscillators();
        self.restore_ram_svop();
        self.configure_training();
        let is_erista = self.fuses.soc_type() == SocType::Erista;
        if is_erista {
            self.stop_unneeded_clocks();
        }
        self.initialize_cluster();
        if is_erista {
            self.restore_secure_memory();
        }
        self.lock_secrets();
        self.power_on_core();
    }

    #[doc(alias = "ConfigureMiscSystemDebug")]
    fn configure_debugging(&self) {
        let power = self.power.registers();
        self.apb_misc.write_fields(
            apb_misc::PP_CONFIG_CTL,
            apb_misc::PP_CONFIG_CTL_TBE.value(Switch::Enable),
        );

        // Most likely, this was meant for consoles that are not in this mode.
        let is_production = self.fuses.is_odm_production_mode();
        if is_production {
            let is_jtag_enabled =
                power.get(pmc::STICKY_BITS, pmc::STICKY_BITS_JTAG_STS) == InvertedSwitch::Enable;
            let jtag = switch(is_jtag_enabled);
            self.system.modify(
                sb::PFCFG,
                sb::PFCFG_DBGEN.value(jtag)
                    | sb::PFCFG_SPNIDEN.value(jtag)
                    | sb::PFCFG_NIDEN.value(Switch::Enable)
                    | sb::PFCFG_SPIDEN.value(Switch::Disable),
            );
            self.apb_misc.modify(
                apb_misc::PP_CONFIG_CTL,
                apb_misc::PP_CONFIG_CTL_JTAG.value(jtag),
            );
        }
        power.modify(
            pmc::STICKY_BITS,
            pmc::STICKY_BITS_HDA_LPBK_DIS.value(switch(is_production)),
        );

        // The controllers for USB 3 and SATA need this input.
        self.pinmux.modify(
            pinmux::AUX_GPIO_PA6,
            pinmux::AUX_E_INPUT.value(Switch::Enable),
        );
    }

    #[doc(alias = "ConfigureOscillators")]
    fn configure_oscillators(&self) {
        let clocks = self.clocks.registers();
        let drive_strength = self
            .power
            .registers()
            .get(pmc::OSC_EDPD_OVER, pmc::OSC_EDPD_OVER_XOFS);
        clocks.modify(
            clkrst::OSC_CTRL,
            clkrst::OSC_CTRL_XOE.value(Switch::Enable)
                | clkrst::OSC_CTRL_XOFS.value(drive_strength),
        );

        clocks.write_fields(
            clkrst::SPARE_REG0,
            clkrst::SPARE_REG0_CLK_M_DIVISOR.value(SpareReg0ClkMDivisor::ClkMDivisor2),
        );
        clocks.read(clkrst::SPARE_REG0);

        // The clock has 19.2 MHz, which is 96 / 5.
        self.timer_registers.write_fields(
            timer::TIMERUS_USEC_CFG,
            timer::USEC_CFG_USEC_DIVIDEND.value(5 - 1) | timer::USEC_CFG_USEC_DIVISOR.value(96 - 1),
        );
    }

    /// Undoes what the boot ROM of Erista does for its memory test.
    #[doc(alias = "ApplyMbistWorkaround")]
    fn stop_unneeded_clocks(&self) {
        let clocks = self.clocks.registers();
        for overrides in [
            clkrst::LVL2_CLK_GATE_OVRA,
            clkrst::LVL2_CLK_GATE_OVRB,
            clkrst::LVL2_CLK_GATE_OVRC,
            clkrst::LVL2_CLK_GATE_OVRD,
            clkrst::LVL2_CLK_GATE_OVRE,
        ] {
            clocks.write(overrides, 0);
        }
        for (bank, needed) in NEEDED_CLOCKS {
            let running = clocks.read(bank.clock());
            clocks.write(bank.clock_clear(), running & !needed);
        }

        let has_second_channel = emc::FBIO_CFG7_CH1_ENABLE.value(Switch::Enable);
        if self.emc.has(emc::FBIO_CFG7, has_second_channel) {
            self.start_clock(Device::MC1);
        }
    }

    fn start_clock(&self, device: Device) {
        self.clocks
            .registers()
            .write_fields(device.bank().clock_set(), device.value(Switch::Enable));
    }

    fn stop_clock(&self, device: Device) {
        self.clocks
            .registers()
            .write_fields(device.bank().clock_clear(), device.value(Switch::Enable));
    }

    fn start_reset(&self, device: Device) {
        self.clocks
            .registers()
            .write_fields(device.bank().reset_set(), device.value(Switch::Enable));
    }

    fn end_reset(&self, device: Device) {
        self.clocks
            .registers()
            .write_fields(device.bank().reset_clear(), device.value(Switch::Enable));
    }
}

/// Resets the console. The program does this if it cannot go on.
#[doc(alias = "ExceptionHandler")]
pub fn reset(power: &impl Registers<Pmc>) {
    power.write_fields(pmc::CNTRL, pmc::CNTRL_MAIN_RESET.value(Switch::Enable));
}

fn switch(is_enabled: bool) -> Switch {
    match is_enabled {
        true => Switch::Enable,
        false => Switch::Disable,
    }
}

fn wait_for<B: Block>(registers: &impl Registers<B>, register: Register<B>, value: FieldSet<B>) {
    while !registers.has(register, value) {}
}

fn wait_while<B: Block>(registers: &impl Registers<B>, register: Register<B>, value: FieldSet<B>) {
    while registers.has(register, value) {}
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::Event;

    use super::*;
    use crate::testing::{Console, ICOSA, IOWA, METADATA};

    const HANDLER: u32 = 0x4001_0260;

    #[test]
    fn the_order_of_the_steps() {
        let console = Console::new(ICOSA);
        let mut memory = console.sleep();
        let mut devices = console.devices(&mut memory);
        devices.wake_up(METADATA, Metadata::ADDRESS, HANDLER);
        let events = console.bus.take();
        let position = |event| events.iter().position(|other| *other == event).unwrap();
        let steps = [
            Event::Write("evp", 0x21C, HANDLER),
            Event::Write("mc", 0xCF8, 0x8F),
            Event::Write("apb", 0x24, 0x80),
            // The registers of the fuses become visible.
            Event::Write("clkrst", 0x48, 1 << 28),
            Event::Write("timer", 0x14, 0x45F),
            Event::Write("apb", 0x810, 2 << 24),
            Event::Write("emc", 0xC30, 0),
            Event::Write("clkrst", 0xF8, 0),
            Event::Write("sb", 0x230, 0x7C01_2801),
            Event::Write("pmc", 0xB24, 0),
            Event::Write("clkrst", 0x454, 1 << 16 | 1),
        ];
        let positions = steps.map(position);
        assert!(positions.is_sorted(), "{positions:?}");
        assert_eq!(events.last(), Some(&steps[10]));
        assert_eq!(memory.secure, Console::secure_memory());
    }

    #[test]
    fn mariko_restores_the_memory_itself() {
        let console = Console::new(IOWA);
        let mut memory = console.sleep();
        let stored = memory.encrypted.clone();
        let mut devices = console.devices(&mut memory);
        devices.wake_up(METADATA, Metadata::ADDRESS, HANDLER);
        let events = console.bus.take();
        assert!(!events.contains(&Event::Write("clkrst", 0xF8, 0)));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::Write("se", ..)))
        );
        assert_eq!(memory.encrypted, stored);
        assert_eq!(memory.secure, vec![0; stored.len()]);
    }

    #[test]
    fn older_systems_can_use_dram() {
        let console = Console::new(ICOSA);
        let mut memory = console.sleep();
        let mut devices = console.devices(&mut memory);
        let metadata = Metadata {
            target_firmware: TargetFirmware::V3_0_2,
            ..METADATA
        };
        devices.wake_up(metadata, Metadata::ADDRESS, HANDLER);
        assert!(
            !console
                .bus
                .take_writes()
                .iter()
                .any(|write| write.0 == "mc")
        );
    }

    fn wake_up(change: impl FnOnce(&Console, &mut Metadata, &mut usize)) {
        let console = Console::new(IOWA);
        let mut memory = console.sleep();
        let mut devices = console.devices(&mut memory);
        let (mut metadata, mut address) = (METADATA, Metadata::ADDRESS);
        change(&console, &mut metadata, &mut address);
        devices.wake_up(metadata, address, HANDLER);
    }

    #[test]
    #[should_panic(expected = "invalid metadata")]
    fn checks_the_metadata() {
        wake_up(|_, metadata, _| metadata.magic += 1);
    }

    #[test]
    #[should_panic(expected = "firmware is misplaced")]
    fn checks_the_address() {
        wake_up(|_, _, address| *address += 4);
    }

    #[test]
    #[should_panic(expected = "this is not the boot processor")]
    fn checks_the_processor() {
        wake_up(|console, _, _| console.processor.preset(pg_up::TAG, 0x5555_5555));
    }

    #[test]
    fn debugging_follows_the_fuses() {
        for (mode, sticky_bits, pfcfg, config, new_sticky_bits) in [
            (0, 0, None, 0x80, 0),
            (1, 0, Some(0b1101), 0xC0, 1),
            (1, 1 << 6, Some(0b0100), 0x80, 1 << 6 | 1),
        ] {
            let console = Console::new(ICOSA);
            let mut memory = console.sleep();
            let devices = console.devices(&mut memory);
            console
                .fuses
                .preset(ams_exo_soc::fuse::registers::SECURITY_MODE, mode);
            console.pmc.preset(pmc::STICKY_BITS, sticky_bits);
            console.system.preset(sb::PFCFG, 0b10);
            devices.configure_debugging();
            assert_eq!(console.system.peek(sb::PFCFG), pfcfg.unwrap_or(0b10));
            assert_eq!(devices.apb_misc.peek(apb_misc::PP_CONFIG_CTL), config);
            assert_eq!(console.pmc.peek(pmc::STICKY_BITS), new_sticky_bits);
            assert_eq!(devices.pinmux.peek(pinmux::AUX_GPIO_PA6), 1 << 6);
        }
    }

    #[test]
    fn sets_the_oscillator_up() {
        let console = Console::new(ICOSA);
        let mut memory = console.sleep();
        let devices = console.devices(&mut memory);
        console.pmc.preset(pmc::OSC_EDPD_OVER, 0x7F);
        devices
            .clocks
            .registers()
            .preset(clkrst::OSC_CTRL, 0x5000_0000);
        devices.configure_oscillators();
        assert_eq!(
            console.bus.take_writes(),
            [
                ("clkrst", 0x50, 0x5000_03F1),
                ("clkrst", 0x55C, 1 << 2),
                ("timer", 0x14, 0x45F),
            ]
        );
    }

    #[test]
    fn stops_clocks() {
        let console = Console::new(ICOSA);
        let mut memory = console.sleep();
        let devices = console.devices(&mut memory);
        for bank in NEEDED_CLOCKS.map(|(bank, _)| bank) {
            devices.clocks.registers().preset(bank.clock(), u32::MAX);
        }
        devices.emc.preset(emc::FBIO_CFG7, 0b010);
        devices.stop_unneeded_clocks();
        let stopped = [
            ("clkrst", 0x0F8, 0),
            ("clkrst", 0x0FC, 0),
            ("clkrst", 0x3A0, 0),
            ("clkrst", 0x3A4, 0),
            ("clkrst", 0x554, 0),
            ("clkrst", 0x324, !0x8000_0130),
            ("clkrst", 0x32C, !0x0200_00C1),
            ("clkrst", 0x334, !0x01F0_0200),
            ("clkrst", 0x444, !0xC040_0008),
            ("clkrst", 0x44C, !0x0020_00FC),
            ("clkrst", 0x288, !0x2300_4780),
            ("clkrst", 0x2A0, !0x0000_0300),
        ];
        assert_eq!(console.bus.take_writes(), stopped);

        devices.emc.preset(emc::FBIO_CFG7, 0b110);
        devices.stop_unneeded_clocks();
        assert_eq!(
            console.bus.take_writes().last(),
            Some(&("clkrst", 0x448, 1 << 30))
        );
    }

    #[test]
    fn resets_after_errors() {
        let console = Console::new(ICOSA);
        reset(&console.pmc);
        assert_eq!(console.bus.take_writes(), [("pmc", 0, 0x10)]);
    }
}
