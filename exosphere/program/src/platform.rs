// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the monitor needs from the processor, and the devices that it owns.

use core::fmt;

use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_se::{DeviceList, SecurityEngine};
use ams_exo_soc::actmon::{ActivityMonitor, BpmpMonitor};
use ams_exo_soc::charger::Charger;
use ams_exo_soc::clkrst::ClockController;
use ams_exo_soc::flow::FlowController;
use ams_exo_soc::fuse::Fuses;
use ams_exo_soc::fuse::registers::Fuse;
use ams_exo_soc::gic::{GicCpuInterface, GicDistributor, InterruptController};
use ams_exo_soc::gpio::Gpio;
use ams_exo_soc::i2c::I2cController;
use ams_exo_soc::log::Log;
use ams_exo_soc::pinmux::Pins;
use ams_exo_soc::pmc::PowerController;
use ams_exo_soc::uart::Uart;
use ams_exo_soc::{DmaMemory, SystemTimer};
use ams_reg::{Block, Registers};
use ams_tegra::ahb_arbc::AhbArbc;
use ams_tegra::apb_misc::ApbMisc;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::evp::Evp;
use ams_tegra::flow_ctlr::FlowCtlr;
use ams_tegra::i2c::I2c;
use ams_tegra::mc::Mc;
use ams_tegra::pinmux::Pinmux;
use ams_tegra::pmc::Pmc;
use ams_tegra::sb::Sb;
use ams_tegra::sysctr0::Sysctr0;
use ams_tegra::timer as timer_regs;
use ams_util::Timer;

use crate::cpu::DebugRegisters;
use crate::mapping::Window;

/// The processor and the memory around the monitor.
pub trait Platform {
    type Io<B: Block>: Registers<B>;
    type Memory: DmaMemory;
    type Timer: MonitorTimer + Clone;

    #[doc(alias = "GetCurrentCoreId")]
    fn current_core(&self) -> usize;

    #[doc(alias = "IsJtagEnabled")]
    fn is_jtag_enabled(&self) -> bool;

    /// Sets the OS lock and returns the debug registers. The entry code takes
    /// the lock off again.
    #[doc(alias = "SaveDebugRegisters")]
    fn lock_debug_registers(&mut self) -> DebugRegisters;

    #[doc(alias = "RestoreDebugRegisters")]
    fn set_debug_registers(&mut self, registers: &DebugRegisters);

    /// Shows a page of physical memory in a window. The caller has checked the
    /// address.
    fn map(&mut self, window: Window, address: u64);

    /// Writes the page back to memory and closes the window.
    fn unmap(&mut self, window: Window);

    /// Copies from a window. The range is in the page.
    fn read(&self, window: Window, offset: usize, output: &mut [u8]);

    /// Copies to a window. The range is in the page.
    fn write(&mut self, window: Window, offset: usize, input: &[u8]);

    /// Returns a list of the normal world for the security engine. The caller
    /// has checked that the address is in the first 4 MiB of DRAM.
    fn device_list(&self, address: u32) -> DeviceList;
}

/// A clock that also gives access to its register block.
pub trait MonitorTimer: Timer {
    fn registers(&self) -> &impl Registers<timer_regs::Timer>;
}

impl<R: Registers<timer_regs::Timer>> MonitorTimer for &SystemTimer<R> {
    fn registers(&self) -> &impl Registers<timer_regs::Timer> {
        (**self).registers()
    }
}

/// All devices of the monitor.
pub struct Devices<P: Platform> {
    pub timer: P::Timer,
    pub engine: SecurityEngine<P::Io<SecurityEngineBlock>, P::Memory>,
    pub fuses: Fuses<P::Io<Fuse>>,
    pub power: PowerController<P::Io<Pmc>>,
    pub clocks: ClockController<P::Io<ClkRst>>,
    pub flow: FlowController<P::Io<FlowCtlr>>,
    pub interrupts: InterruptController<P::Io<GicDistributor>, P::Io<GicCpuInterface>>,
    pub pins: Pins<P::Io<Pinmux>, P::Io<Gpio>>,
    pub log: Log<P::Io<Uart>, P::Timer>,
    pub activity: BpmpMonitor<P::Io<ActivityMonitor>>,
    pub i2c1: I2cController<P::Io<I2c>, P::Timer>,
    pub i2c5: I2cController<P::Io<I2c>, P::Timer>,
    pub memory_controller: P::Io<Mc>,
    pub memory_controller0: P::Io<Mc>,
    pub memory_controller1: P::Io<Mc>,
    pub apb_misc: P::Io<ApbMisc>,
    pub bus: P::Io<AhbArbc>,
    pub vectors: P::Io<Evp>,
    pub secure_boot: P::Io<Sb>,
    pub system_counter: P::Io<Sysctr0>,
}

impl<P: Platform> fmt::Debug for Devices<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Devices").finish_non_exhaustive()
    }
}

impl<P: Platform> Devices<P> {
    pub(crate) fn charger(&self) -> Charger<&I2cController<P::Io<I2c>, P::Timer>> {
        Charger::new(&self.i2c1)
    }
}
