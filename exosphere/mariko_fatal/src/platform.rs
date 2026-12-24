// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the program needs from the console, and what the drivers of other crates
//! need from the program.

use core::fmt;
use core::marker::PhantomData;

use ams_dd::DataCache;
use ams_display::DisplayHardware;
use ams_display::registers::dc::Dc;
use ams_display::registers::dsi::Dsi;
use ams_exo_soc::gpio::Gpio;
use ams_exo_soc::i2c::{I2cBus, I2cController};
use ams_exo_soc::uart::Uart;
use ams_reg::{Block, Registers};
use ams_sdmmc::{Environment, Soc};
use ams_tegra::apb_misc::ApbMisc;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::i2c::I2c;
use ams_tegra::mc::Mc;
use ams_tegra::mipi_cal::MipiCal;
use ams_tegra::pinmux::Pinmux;
use ams_tegra::pmc::Pmc;
use ams_util::Timer;

/// The physical address of a register block.
///
/// Only this crate creates these, so a [`Platform`] can rely on the address and
/// the type to belong together.
pub struct Location<B> {
    address: u64,
    marker: PhantomData<fn() -> B>,
}

impl<B: Block> Location<B> {
    pub(crate) const fn new(address: u64) -> Self {
        Self {
            address,
            marker: PhantomData,
        }
    }

    pub const fn address(self) -> u64 {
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

pub(crate) const APB_MISC: Location<ApbMisc> = Location::new(0x7000_0000);
pub(crate) const CLK_RST: Location<ClkRst> = Location::new(0x6000_6000);
pub(crate) const DC: Location<Dc> = Location::new(0x5420_0000);
pub(crate) const DSI: Location<Dsi> = Location::new(0x5430_0000);
pub(crate) const GPIO: Location<Gpio> = Location::new(0x6000_D000);
pub(crate) const I2C1: Location<I2c> = Location::new(0x7000_C000);
pub(crate) const I2C5: Location<I2c> = Location::new(0x7000_D000);
pub(crate) const MEMORY_CONTROLLER: Location<Mc> = Location::new(0x7001_9000);
pub(crate) const MIPI_CAL: Location<MipiCal> = Location::new(0x700E_3000);
pub(crate) const PINMUX: Location<Pinmux> = Location::new(0x7000_0000);
pub(crate) const PMC: Location<Pmc> = Location::new(0x7000_E400);
pub(crate) const UART: Location<Uart> = Location::new(0x7000_6000);

/// The main processor and what is around it.
pub trait Platform: Timer + DataCache + Clone {
    type Io<B: Block>: Registers<B>;

    fn registers<B: Block>(&self, location: Location<B>) -> Self::Io<B>;
}

macro_rules! forward {
    ($($name:ident),*) => {$(
        impl<P: Platform> Timer for $name<P> {
            fn now_us(&self) -> u32 {
                self.platform.now_us()
            }

            fn wait_us(&self, us: u32) {
                self.platform.wait_us(us);
            }
        }

        impl<P: Platform> DataCache for $name<P> {
            fn store(&self, buffer: &[u8]) {
                self.platform.store(buffer);
            }

            fn flush(&self, buffer: &[u8]) {
                self.platform.flush(buffer);
            }

            fn invalidate(&self, buffer: &mut [u8]) {
                self.platform.invalidate(buffer);
            }
        }

        impl<P: Platform> fmt::Debug for $name<P> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }
    )*};
}

forward!(StorageDevices, DisplayDevices);

/// What the driver for the SD card uses.
///
/// The memory controller maps the buffer to the same address that the program
/// uses, so buffers do not need another address for the device.
pub struct StorageDevices<P> {
    platform: P,
}

impl<P: Platform> StorageDevices<P> {
    pub const fn new(platform: P) -> Self {
        Self { platform }
    }
}

impl<P: Platform> Environment for StorageDevices<P> {
    type Registers<B: Block> = P::Io<B>;

    fn registers<B: Block>(&self, location: ams_sdmmc::Location<B>) -> P::Io<B> {
        self.platform.registers(Location::new(location.address()))
    }

    fn soc(&self) -> Soc {
        Soc::Mariko
    }
}

/// What the driver for the display uses.
pub struct DisplayDevices<P: Platform> {
    platform: P,
    clk_rst: P::Io<ClkRst>,
    pmc: P::Io<Pmc>,
    apb_misc: P::Io<ApbMisc>,
    pinmux: P::Io<Pinmux>,
    gpio: P::Io<Gpio>,
    mipi_cal: P::Io<MipiCal>,
    dc: P::Io<Dc>,
    dsi: P::Io<Dsi>,
    i2c5: I2cController<P::Io<I2c>, P>,
}

impl<P: Platform> DisplayDevices<P> {
    pub fn new(platform: &P) -> Self {
        Self {
            platform: platform.clone(),
            clk_rst: platform.registers(CLK_RST),
            pmc: platform.registers(PMC),
            apb_misc: platform.registers(APB_MISC),
            pinmux: platform.registers(PINMUX),
            gpio: platform.registers(GPIO),
            mipi_cal: platform.registers(MIPI_CAL),
            dc: platform.registers(DC),
            dsi: platform.registers(DSI),
            i2c5: I2cController::new(platform.registers(I2C5), platform.clone()),
        }
    }
}

impl<P: Platform> DisplayHardware for DisplayDevices<P> {
    fn clk_rst(&self) -> &impl Registers<ClkRst> {
        &self.clk_rst
    }

    fn pmc(&self) -> &impl Registers<Pmc> {
        &self.pmc
    }

    fn apb_misc(&self) -> &impl Registers<ApbMisc> {
        &self.apb_misc
    }

    fn pinmux(&self) -> &impl Registers<Pinmux> {
        &self.pinmux
    }

    fn gpio(&self) -> &impl Registers<Gpio> {
        &self.gpio
    }

    fn mipi_cal(&self) -> &impl Registers<MipiCal> {
        &self.mipi_cal
    }

    fn dc(&self) -> &impl Registers<Dc> {
        &self.dc
    }

    fn dsi(&self) -> &impl Registers<Dsi> {
        &self.dsi
    }

    fn write_pmic(&self, register: u8, value: u8) {
        const MAX77620: u8 = 0x3C;
        // The display stays dark if the chip does not answer.
        _ = self.i2c5.send_byte(MAX77620, register, value);
    }
}
