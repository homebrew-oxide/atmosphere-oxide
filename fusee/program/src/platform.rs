// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the boot loader needs from the console, and the devices that it owns.

use core::fmt;
use core::marker::PhantomData;

use ams_display::registers::dc::Dc;
use ams_exo_soc::DmaMemory;
use ams_exo_soc::avp_cache::BpmpCache;
use ams_exo_soc::clkrst::ClockController;
use ams_exo_soc::fuse::Fuses;
use ams_exo_soc::fuse::registers::Fuse;
use ams_exo_soc::gpio::Gpio;
use ams_exo_soc::i2c::I2cController;
use ams_exo_soc::pinmux::Pins;
use ams_exo_soc::tsec::{Host1xSync, Kfuse, SecurityCoprocessor, Tsec};
use ams_reg::{Block, Registers, registers};
use ams_tegra::ahb_arbc::AhbArbc;
use ams_tegra::apb_misc::ApbMisc;
use ams_tegra::avp_cache::AvpCache;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::evp::Evp;
use ams_tegra::flow_ctlr::FlowCtlr;
use ams_tegra::i2c::I2c;
use ams_tegra::i2s::I2s;
use ams_tegra::mc::Mc;
use ams_tegra::pinmux::Pinmux;
use ams_tegra::pmc::Pmc;
use ams_tegra::sb::Sb;
use ams_tegra::sysctr0::Sysctr0;
use ams_tegra::timer as timer_regs;
use ams_util::Timer;

registers! {
    /// The video image compositor.
    pub block Vic: 0x1000;

    #[doc(alias = "NV_PVIC_THI_SLCG_OVERRIDE_LOW_A")]
    THI_SLCG_OVERRIDE_LOW_A = 0x08C;
}

registers! {
    /// The mailbox between this program and the secure monitor.
    pub block Mailbox: 0x200;

    #[doc(alias = "bootloader_state")]
    BOOT_LOADER_STATE = 0x0F8;
    #[doc(alias = "secmon_state")]
    SECURE_MONITOR_STATE = 0x0FC;
}

/// The place of a register block.
///
/// Only this crate creates these, so a [`Platform`] can rely on the address and
/// the type to belong together.
pub struct Location<B> {
    address: usize,
    marker: PhantomData<fn() -> B>,
}

impl<B: Block> Location<B> {
    pub(crate) const fn new(address: usize) -> Self {
        Self {
            address,
            marker: PhantomData,
        }
    }

    pub const fn address(self) -> usize {
        self.address
    }
}

impl<B> Clone for Location<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B> Copy for Location<B> {}

impl<B> fmt::Debug for Location<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Location({:#x})", self.address)
    }
}

/// The fuses, for the programs that only need these.
pub const FUSES: Location<Fuse> = Location::new(0x7000_F800);

/// The boot processor and what is around it.
pub trait Platform {
    type Io<B: Block>: Registers<B>;
    type Memory: DmaMemory;
    type Timer: Timer + Clone;

    fn registers<B: Block>(&self, location: Location<B>) -> Self::Io<B>;

    fn timer(&self) -> Self::Timer;

    fn memory(&self) -> Self::Memory;
}

/// The coprocessor that derives keys on Erista.
pub type KeyProcessor<P> = SecurityCoprocessor<
    <P as Platform>::Io<Tsec>,
    <P as Platform>::Io<Kfuse>,
    <P as Platform>::Io<Host1xSync>,
>;

/// The devices that are used in more than one place.
pub struct Devices<P: Platform> {
    pub memory: P::Memory,
    pub timer: P::Timer,
    pub timer_registers: P::Io<timer_regs::Timer>,
    pub fuses: Fuses<P::Io<Fuse>>,
    pub clocks: ClockController<P::Io<ClkRst>>,
    pub power: P::Io<Pmc>,
    pub pins: Pins<P::Io<Pinmux>, P::Io<Gpio>>,
    pub i2c1: I2cController<P::Io<I2c>, P::Timer>,
    pub i2c5: I2cController<P::Io<I2c>, P::Timer>,
    pub flow: P::Io<FlowCtlr>,
    pub vectors: P::Io<Evp>,
    pub secure_boot: P::Io<Sb>,
    pub memory_controller: P::Io<Mc>,
    pub apb_misc: P::Io<ApbMisc>,
    pub bus: P::Io<AhbArbc>,
    pub sound: P::Io<I2s>,
    pub system_counter: P::Io<Sysctr0>,
    pub display: P::Io<Dc>,
    pub compositor: P::Io<Vic>,
    pub cache: BpmpCache<P::Io<AvpCache>>,
    pub key_processor: KeyProcessor<P>,
    pub mailbox: P::Io<Mailbox>,
}

impl<P: Platform> Devices<P> {
    pub fn new(platform: &P) -> Self {
        let i2c = |address| {
            I2cController::new(platform.registers(Location::new(address)), platform.timer())
        };
        Self {
            memory: platform.memory(),
            timer: platform.timer(),
            timer_registers: platform.registers(Location::new(0x6000_5000)),
            fuses: Fuses::new(platform.registers(FUSES)),
            clocks: ClockController::new(platform.registers(Location::new(0x6000_6000))),
            power: platform.registers(Location::new(0x7000_E400)),
            pins: Pins::new(
                platform.registers(Location::new(0x7000_0000)),
                platform.registers(Location::new(0x6000_D000)),
            ),
            i2c1: i2c(0x7000_C000),
            i2c5: i2c(0x7000_D000),
            flow: platform.registers(Location::new(0x6000_7000)),
            vectors: platform.registers(Location::new(0x6000_F000)),
            secure_boot: platform.registers(Location::new(0x6000_C000)),
            memory_controller: platform.registers(Location::new(0x7001_9000)),
            apb_misc: platform.registers(Location::new(0x7000_0000)),
            bus: platform.registers(Location::new(ams_tegra::ahb_arbc::PHYSICAL_ADDRESS)),
            sound: platform.registers(Location::new(ams_tegra::i2s::PHYSICAL_ADDRESS)),
            system_counter: platform.registers(Location::new(0x700F_0000)),
            display: platform.registers(Location::new(0x5420_0000)),
            compositor: platform.registers(Location::new(0x5434_0000)),
            cache: BpmpCache::new(
                platform.registers(Location::new(ams_tegra::avp_cache::PHYSICAL_ADDRESS)),
            ),
            key_processor: SecurityCoprocessor::new(
                platform.registers(Location::new(0x5450_0000)),
                platform.registers(Location::new(0x7000_FC00)),
                platform.registers(Location::new(0x5000_0000)),
            ),
            mailbox: platform.registers(Location::new(0x4000_0000)),
        }
    }
}

impl<P: Platform> fmt::Debug for Devices<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Devices").finish_non_exhaustive()
    }
}
