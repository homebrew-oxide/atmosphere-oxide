// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Clocks and resets of the devices.

use ams_reg::{Field, FieldSet, FieldType, Register, Registers};
use ams_tegra::Switch;
use ams_tegra::clkrst::{
    self as regs, Bank, BurstState, ClkRst, ClkSourceActmonClkSrc, ClkSourceCsiteClkSrc,
    ClkSourceHost1xClkSrc, ClkSourceSeClkSrc, ClkSourceSor1ClkSrc, ClkSourceTsecClkSrc,
    I2cClockSource, PllLock, PllReference, PllcOutPllcOut1Rstn, SclkSource,
};
use ams_util::Timer;

use crate::fuse::SocType;

/// A device with a clock that the boot programs turn on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    #[doc(alias = "EnableUartAClock")]
    UartA,
    #[doc(alias = "EnableUartBClock")]
    UartB,
    #[doc(alias = "EnableUartCClock")]
    UartC,
    #[doc(alias = "EnableActmonClock")]
    ActivityMonitor,
    #[doc(alias = "EnableI2c1Clock")]
    I2c1,
    #[doc(alias = "EnableI2c5Clock")]
    I2c5,
    /// Use [`ClockController::enable_security_engine`] to turn it on.
    SecurityEngine,
    #[doc(alias = "EnableCldvfsClock")]
    Cldvfs,
    #[doc(alias = "EnableCsiteClock")]
    CoreSight,
    #[doc(alias = "EnableTzramClock")]
    Tzram,
    #[doc(alias = "EnableCache2Clock")]
    Cache2,
    #[doc(alias = "EnableCram2Clock")]
    Cram2,
    #[doc(alias = "EnableHost1xClock")]
    Host1x,
    #[doc(alias = "EnableTsecClock")]
    Tsec,
    #[doc(alias = "EnableSorSafeClock")]
    SorSafe,
    #[doc(alias = "EnableSor0Clock")]
    Sor0,
    #[doc(alias = "EnableSor1Clock")]
    Sor1,
    #[doc(alias = "EnableKfuseClock")]
    Kfuse,
}

struct Parameters {
    bank: Bank,
    index: u32,
    /// The clock source register and its value, with the divider in the low bits.
    source: Option<(Register<ClkRst>, u32)>,
}

impl Device {
    fn parameters(self) -> Parameters {
        fn source<V: FieldType>(
            register: Register<ClkRst>,
            field: Field<ClkRst, V>,
            source: V,
            divider: u32,
        ) -> Option<(Register<ClkRst>, u32)> {
            Some((register, field.value(source).bits() | divider))
        }

        let (bank, index, source) = match self {
            Self::UartA => (
                Bank::L,
                regs::CLK_ENB_UARTA_INDEX,
                source(
                    regs::CLK_SOURCE_UARTA,
                    regs::CLK_SOURCE_UARTA_UARTA_CLK_SRC,
                    I2cClockSource::PllpOut0,
                    0,
                ),
            ),
            Self::UartB => (
                Bank::L,
                regs::CLK_ENB_UARTB_INDEX,
                source(
                    regs::CLK_SOURCE_UARTB,
                    regs::CLK_SOURCE_UARTB_UARTB_CLK_SRC,
                    I2cClockSource::PllpOut0,
                    0,
                ),
            ),
            Self::UartC => (
                Bank::H,
                regs::CLK_ENB_UARTC_INDEX,
                source(
                    regs::CLK_SOURCE_UARTC,
                    regs::CLK_SOURCE_UARTC_UARTC_CLK_SRC,
                    I2cClockSource::PllpOut0,
                    0,
                ),
            ),
            Self::ActivityMonitor => (
                Bank::V,
                regs::CLK_ENB_ACTMON_INDEX,
                source(
                    regs::CLK_SOURCE_ACTMON,
                    regs::CLK_SOURCE_ACTMON_ACTMON_CLK_SRC,
                    ClkSourceActmonClkSrc::ClkM,
                    0,
                ),
            ),
            Self::I2c1 => (
                Bank::L,
                regs::CLK_ENB_I2C1_INDEX,
                source(
                    regs::CLK_SOURCE_I2C1,
                    regs::CLK_SOURCE_I2C1_I2C1_CLK_SRC,
                    I2cClockSource::ClkM,
                    0,
                ),
            ),
            Self::I2c5 => (
                Bank::H,
                regs::CLK_ENB_I2C5_INDEX,
                source(
                    regs::CLK_SOURCE_I2C5,
                    regs::CLK_SOURCE_I2C5_I2C5_CLK_SRC,
                    I2cClockSource::ClkM,
                    0,
                ),
            ),
            Self::SecurityEngine => (
                Bank::V,
                regs::CLK_ENB_SE_INDEX,
                source(
                    regs::CLK_SOURCE_SE,
                    regs::CLK_SOURCE_SE_SE_CLK_SRC,
                    ClkSourceSeClkSrc::PllpOut0,
                    0,
                ),
            ),
            Self::CoreSight => (
                Bank::U,
                regs::CLK_ENB_CSITE_INDEX,
                source(
                    regs::CLK_SOURCE_CSITE,
                    regs::CLK_SOURCE_CSITE_CSITE_CLK_SRC,
                    ClkSourceCsiteClkSrc::PllpOut0,
                    4,
                ),
            ),
            Self::Host1x => (
                Bank::L,
                regs::CLK_ENB_HOST1X_INDEX,
                source(
                    regs::CLK_SOURCE_HOST1X,
                    regs::CLK_SOURCE_HOST1X_HOST1X_CLK_SRC,
                    ClkSourceHost1xClkSrc::PllpOut0,
                    3,
                ),
            ),
            Self::Tsec => (
                Bank::U,
                regs::CLK_ENB_TSEC_INDEX,
                source(
                    regs::CLK_SOURCE_TSEC,
                    regs::CLK_SOURCE_TSEC_TSEC_CLK_SRC,
                    ClkSourceTsecClkSrc::PllpOut0,
                    2,
                ),
            ),
            Self::Sor1 => (
                Bank::X,
                regs::CLK_ENB_SOR1_INDEX,
                source(
                    regs::CLK_SOURCE_SOR1,
                    regs::CLK_SOURCE_SOR1_SOR1_CLK_SRC,
                    ClkSourceSor1ClkSrc::PllpOut0,
                    2,
                ),
            ),
            Self::Cldvfs => (Bank::W, regs::CLK_ENB_DVFS_INDEX, None),
            Self::Tzram => (Bank::V, regs::CLK_ENB_TZRAM_INDEX, None),
            Self::SorSafe => (Bank::Y, regs::CLK_ENB_SOR_SAFE_INDEX, None),
            Self::Sor0 => (Bank::X, regs::CLK_ENB_SOR0_INDEX, None),
            Self::Kfuse => (Bank::H, regs::CLK_ENB_KFUSE_INDEX, None),
            Self::Cache2 => (Bank::L, regs::CLK_ENB_CACHE2_INDEX, None),
            Self::Cram2 => (Bank::U, regs::CLK_ENB_CRAM2_INDEX, None),
        };
        Parameters {
            bank,
            index,
            source,
        }
    }
}

/// The clock rates of the boot processor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BpmpClockRate {
    #[default]
    Mhz408,
    Mhz544,
    Mhz576,
    Mhz589,
}

impl BpmpClockRate {
    const fn pllc_divn(self) -> u32 {
        match self {
            Self::Mhz408 => 0,
            Self::Mhz544 => 85,
            Self::Mhz576 => 90,
            Self::Mhz589 => 92,
        }
    }
}

/// The clock and reset controller.
#[derive(Debug)]
#[doc(alias = "clkrst")]
pub struct ClockController<R> {
    registers: R,
    bpmp_rate: BpmpClockRate,
}

impl<R: Registers<ClkRst>> ClockController<R> {
    pub const fn new(registers: R) -> Self {
        Self {
            registers,
            bpmp_rate: BpmpClockRate::Mhz408,
        }
    }

    /// Returns the block for the settings that do not belong to this driver.
    pub const fn registers(&self) -> &R {
        &self.registers
    }

    /// Makes all fuse registers readable.
    #[doc(alias = "SetFuseVisibility")]
    pub fn set_fuse_visibility(&self, visible: bool) {
        let visible = regs::MISC_CLK_ENB_CFG_ALL_VISIBLE.value(visible.into());
        self.registers.modify(regs::MISC_CLK_ENB, visible);
    }

    /// Resets a device and starts its clock.
    pub fn enable(&self, device: Device) {
        let Parameters {
            bank,
            index,
            source,
        } = device.parameters();
        self.registers.set_bits(bank.reset(), 1 << index);
        self.registers.clear_bits(bank.clock(), 1 << index);
        if let Some((register, value)) = source {
            self.registers.write(register, value);
        }
        self.registers.set_bits(bank.clock(), 1 << index);
        self.registers.clear_bits(bank.reset(), 1 << index);
    }

    /// Holds a device in reset and stops its clock.
    pub fn disable(&self, device: Device) {
        let Parameters { bank, index, .. } = device.parameters();
        self.registers.set_bits(bank.reset(), 1 << index);
        self.registers.clear_bits(bank.clock(), 1 << index);
    }

    #[doc(alias = "EnableSeClock")]
    pub fn enable_security_engine(&self, soc_type: SocType) {
        self.enable(Device::SecurityEngine);
        if soc_type == SocType::Mariko {
            let lock = regs::CLK_SOURCE_SE_CLK_LOCK.value(Switch::Enable);
            self.registers.modify(regs::CLK_SOURCE_SE, lock);
        }
    }

    #[doc(alias = "GetBpmpClockRate")]
    pub const fn bpmp_clock_rate(&self) -> BpmpClockRate {
        self.bpmp_rate
    }

    /// Changes the clock rate of the boot processor and returns the old one.
    #[doc(alias = "SetBpmpClockRate")]
    pub fn set_bpmp_clock_rate(
        &mut self,
        rate: BpmpClockRate,
        timer: &impl Timer,
    ) -> BpmpClockRate {
        let previous = core::mem::replace(&mut self.bpmp_rate, rate);
        if rate == previous {
            return previous;
        }

        if rate == BpmpClockRate::Mhz408 {
            self.set_system_clock(SclkSource::PllpOut0, SclkSource::Clkm);
            timer.wait_us(1_000);
            self.set_bus_dividers(2);
            self.disable_pllc(timer);
        } else {
            if previous != BpmpClockRate::Mhz408 {
                // PLLC cannot change while it is in use.
                self.set_system_clock(SclkSource::PllpOut0, SclkSource::PllpOut0);
                timer.wait_us(1_000);
            }
            self.enable_pllc(rate, timer);
            self.set_bus_dividers(3);
            self.set_system_clock(SclkSource::PllcOut1, SclkSource::Clkm);
        }
        previous
    }

    fn set_system_clock(&self, run: SclkSource, idle: SclkSource) {
        self.registers.write_fields(
            regs::SCLK_BURST_POLICY,
            regs::SCLK_BURST_POLICY_SYS_STATE.value(BurstState::Run)
                | regs::SCLK_BURST_POLICY_SWAKEUP_FIQ_SOURCE.value(SclkSource::PllpOut0)
                | regs::SCLK_BURST_POLICY_SWAKEUP_IRQ_SOURCE.value(SclkSource::PllpOut0)
                | regs::SCLK_BURST_POLICY_SWAKEUP_RUN_SOURCE.value(run)
                | regs::SCLK_BURST_POLICY_SWAKEUP_IDLE_SOURCE.value(idle),
        );
    }

    fn set_bus_dividers(&self, apb_rate: u32) {
        let rate = regs::CLK_SYSTEM_RATE_APB_RATE.value(apb_rate);
        self.registers.write_fields(regs::CLK_SYSTEM_RATE, rate);
    }

    fn enable_pllc(&self, rate: BpmpClockRate, timer: &impl Timer) {
        let divn = regs::PLLC_BASE_PLLC_DIVN.value(rate.pllc_divn());
        let enable = regs::PLLC_BASE_PLLC_ENABLE.value(Switch::Enable);
        let is_enabled = self.registers.has(regs::PLLC_BASE, enable);
        if is_enabled && self.registers.has(regs::PLLC_BASE, divn) {
            return;
        }

        // Take the PLL out of reset with its default loop settings.
        let misc = self.registers.read(regs::PLLC_MISC);
        self.registers
            .write(regs::PLLC_MISC, (misc & 0xBFF0_000F) | (0x80000 << 4));
        self.registers.set_bits(regs::PLLC_MISC2, 0xF0 << 8);

        self.registers.modify(
            regs::PLLC_BASE,
            regs::PLLC_BASE_PLLC_ENABLE.value(Switch::Disable),
        );
        self.registers.clear_bits(regs::PLLC_MISC1, PLLC_MISC1_IDDQ);
        timer.wait_us(10);

        self.registers
            .write_fields(regs::PLLC_BASE, regs::PLLC_BASE_PLLC_DIVM.value(4) | divn);
        self.registers.modify(regs::PLLC_BASE, enable);
        let locked = regs::PLLC_BASE_PLLC_LOCK.value(PllLock::Lock);
        while !self.registers.has(regs::PLLC_BASE, locked) {}

        self.registers
            .write_fields(regs::PLLC_OUT, regs::PLLC_OUT_PLLC_OUT1_RATIO.value(1));
        self.registers.modify(
            regs::PLLC_OUT,
            pllc_out1(PllcOutPllcOut1Rstn::ResetDisable, Switch::Enable),
        );
        timer.wait_us(1_000);
    }

    fn disable_pllc(&self, timer: &impl Timer) {
        self.registers.modify(
            regs::PLLC_OUT,
            pllc_out1(PllcOutPllcOut1Rstn::ResetEnable, Switch::Disable),
        );
        self.registers.modify(
            regs::PLLC_BASE,
            regs::PLLC_BASE_PLLC_ENABLE.value(Switch::Disable),
        );
        self.registers.modify(
            regs::PLLC_BASE,
            regs::PLLC_BASE_PLLC_REF_DIS.value(PllReference::RefDisable),
        );
        self.registers.set_bits(regs::PLLC_MISC1, PLLC_MISC1_IDDQ);
        self.registers.set_bits(regs::PLLC_MISC, PLLC_MISC_RESET);
        timer.wait_us(10);
    }
}

const PLLC_MISC1_IDDQ: u32 = 1 << 27;
const PLLC_MISC_RESET: u32 = 1 << 30;

fn pllc_out1(reset: PllcOutPllcOut1Rstn, clock: Switch) -> FieldSet<ClkRst> {
    regs::PLLC_OUT_PLLC_OUT1_RSTN.value(reset) | regs::PLLC_OUT_PLLC_OUT1_CLKEN.value(clock)
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::{Bus, Event};

    use super::*;

    #[test]
    fn enables_and_disables_devices() {
        let bus = Bus::new();
        let clocks = ClockController::new(bus.block("car"));

        clocks.enable(Device::CoreSight);
        let (reset, clock) = (Bank::U.reset().offset(), Bank::U.clock().offset());
        assert_eq!(
            bus.take_writes(),
            [
                ("car", reset, 1 << 9),
                ("car", clock, 0),
                ("car", 0x1D4, 4),
                ("car", clock, 1 << 9),
                ("car", reset, 0)
            ]
        );

        clocks.enable(Device::Kfuse);
        assert_eq!(bus.take_writes().len(), 4);
        clocks.disable(Device::Kfuse);
        let (reset, clock) = (Bank::H.reset().offset(), Bank::H.clock().offset());
        assert_eq!(
            bus.take_writes(),
            [("car", reset, 1 << 8), ("car", clock, 0)]
        );
    }

    #[test]
    fn selects_clock_sources() {
        let bus = Bus::new();
        let clocks = ClockController::new(bus.block("car"));
        let source = |device, offset| {
            clocks.enable(device);
            let mut writes = bus.take_writes().into_iter();
            writes.find(|write| write.1 == offset).unwrap().2
        };
        assert_eq!(source(Device::I2c1, 0x124), 6 << 29);
        assert_eq!(source(Device::I2c5, 0x128), 6 << 29);
        assert_eq!(source(Device::ActivityMonitor, 0x3E8), 6 << 29);
        assert_eq!(source(Device::Host1x, 0x180), 4 << 29 | 3);
        assert_eq!(source(Device::Tsec, 0x1F4), 2);
        assert_eq!(source(Device::Sor1, 0x410), 2);
        assert_eq!(source(Device::UartC, 0x1A0), 0);
    }

    #[test]
    fn locks_the_security_engine_clock_on_mariko() {
        let bus = Bus::new();
        let clocks = ClockController::new(bus.block("car"));
        clocks.enable_security_engine(SocType::Erista);
        assert_eq!(bus.take_writes().len(), 5);
        clocks.enable_security_engine(SocType::Mariko);
        assert_eq!(bus.take_writes()[5], ("car", 0x42C, 0x100));
    }

    #[test]
    fn changes_the_boot_processor_clock() {
        let bus = Bus::new();
        let registers = bus.block("car");
        registers.on_write(regs::PLLC_BASE, |value| match value & 1 << 30 {
            0 => value,
            _ => value | 1 << 27,
        });
        let mut clocks = ClockController::new(registers);

        let old = clocks.set_bpmp_clock_rate(BpmpClockRate::Mhz589, &bus.timer());
        assert_eq!(old, BpmpClockRate::Mhz408);
        assert_eq!(
            bus.take(),
            [
                Event::Write("car", 0x088, 0x0080_0000),
                Event::Write("car", 0x5D0, 0xF000),
                Event::Write("car", 0x080, 0),
                Event::Write("car", 0x08C, 0),
                Event::Wait(10),
                Event::Write("car", 0x080, 92 << 10 | 4),
                Event::Write("car", 0x080, 1 << 30 | 92 << 10 | 4),
                Event::Write("car", 0x084, 0x100),
                Event::Write("car", 0x084, 0x103),
                Event::Wait(1000),
                Event::Write("car", 0x030, 3),
                Event::Write("car", 0x028, 0x2000_3310)
            ]
        );

        let old = clocks.set_bpmp_clock_rate(BpmpClockRate::Mhz408, &bus.timer());
        assert_eq!(old, BpmpClockRate::Mhz589);
        let events = bus.take();
        assert_eq!(
            events[..3],
            [
                Event::Write("car", 0x028, 0x2000_3330),
                Event::Wait(1000),
                Event::Write("car", 0x030, 2)
            ]
        );
        assert_eq!(
            events[events.len() - 3..],
            [
                Event::Write("car", 0x08C, 1 << 27),
                Event::Write("car", 0x088, 0x4080_0000),
                Event::Wait(10)
            ]
        );
    }
}
