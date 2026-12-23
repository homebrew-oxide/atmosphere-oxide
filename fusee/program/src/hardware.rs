// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the drivers of other crates need from the console.

use core::fmt;

use ams_dd::DataCache;
use ams_display::DisplayHardware;
use ams_display::registers::dc::Dc;
use ams_display::registers::dsi::Dsi;
use ams_exo_soc::avp_cache::BpmpCache;
use ams_exo_soc::fuse::SocType;
use ams_exo_soc::gpio::Gpio;
use ams_exo_soc::i2c::{I2cBus, I2cController};
use ams_exo_soc::pmic::Pmic;
use ams_fusee_mtc::TrainingHardware;
use ams_fusee_sdram::SdramHardware;
use ams_reg::{Block, Registers};
use ams_sdmmc::{Environment, Soc};
use ams_tegra::ahb_arbc::AhbArbc;
use ams_tegra::apb_misc::ApbMisc;
use ams_tegra::avp_cache::{self, AvpCache};
use ams_tegra::clkrst::ClkRst;
use ams_tegra::emc::{self, Emc};
use ams_tegra::i2c::I2c;
use ams_tegra::mc::Mc;
use ams_tegra::mipi_cal::MipiCal;
use ams_tegra::pinmux::Pinmux;
use ams_tegra::pmc::Pmc;
use ams_util::Timer;

use crate::platform::{Devices, Location, Platform};

const APB_MISC: usize = 0x7000_0000;
const CLK_RST: usize = 0x6000_6000;
const PMC: usize = 0x7000_E400;

macro_rules! timer {
    ($($name:ident $(<$lifetime:lifetime>)?),*) => {$(
        impl<$($lifetime,)? P: Platform> Timer for $name<$($lifetime,)? P> {
            fn now_us(&self) -> u32 {
                self.timer().now_us()
            }

            fn wait_us(&self, us: u32) {
                self.timer().wait_us(us);
            }
        }

        impl<$($lifetime,)? P: Platform> fmt::Debug for $name<$($lifetime,)? P> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }
    )*};
}

timer!(
    SdramDevices<'a>,
    TrainingDevices,
    DisplayDevices,
    StorageDevices
);

macro_rules! cache {
    ($($name:ident),*) => {$(
        impl<P: Platform> DataCache for $name<P> {
            fn store(&self, buffer: &[u8]) {
                self.cache.store(buffer);
            }

            fn flush(&self, buffer: &[u8]) {
                self.cache.flush(buffer);
            }

            fn invalidate(&self, buffer: &mut [u8]) {
                self.cache.invalidate(buffer);
            }
        }
    )*};
}

cache!(DisplayDevices, StorageDevices);

fn cache<P: Platform>(platform: &P) -> BpmpCache<P::Io<AvpCache>> {
    BpmpCache::new(platform.registers(Location::new(avp_cache::PHYSICAL_ADDRESS)))
}

/// What turns the memory on.
pub struct SdramDevices<'a, P: Platform> {
    devices: &'a Devices<P>,
    emc: P::Io<Emc>,
}

impl<'a, P: Platform> SdramDevices<'a, P> {
    pub fn new(platform: &P, devices: &'a Devices<P>) -> Self {
        Self {
            devices,
            emc: platform.registers(Location::new(emc::PHYSICAL_ADDRESS)),
        }
    }

    fn timer(&self) -> &P::Timer {
        &self.devices.timer
    }
}

impl<P: Platform> SdramHardware for SdramDevices<'_, P> {
    fn clk_rst(&self) -> &impl Registers<ClkRst> {
        self.devices.clocks.registers()
    }

    fn pmc(&self) -> &impl Registers<Pmc> {
        &self.devices.power
    }

    fn apb_misc(&self) -> &impl Registers<ApbMisc> {
        &self.devices.apb_misc
    }

    fn ahb_arbc(&self) -> &impl Registers<AhbArbc> {
        &self.devices.bus
    }

    fn mc(&self) -> &impl Registers<Mc> {
        &self.devices.memory_controller
    }

    fn emc(&self) -> &impl Registers<Emc> {
        &self.emc
    }

    fn enable_vdd_memory(&self, soc_type: SocType) {
        Pmic::new(&self.devices.i2c5).enable_vdd_memory(soc_type);
    }
}

/// What trains the memory.
pub struct TrainingDevices<P: Platform> {
    timer: P::Timer,
    clk_rst: P::Io<ClkRst>,
    mc: P::Io<Mc>,
    emc: P::Io<Emc>,
    channels: [P::Io<Emc>; 2],
}

impl<P: Platform> TrainingDevices<P> {
    pub fn new(platform: &P) -> Self {
        let emc = |offset| platform.registers(Location::new(emc::PHYSICAL_ADDRESS + offset));
        Self {
            timer: platform.timer(),
            clk_rst: platform.registers(Location::new(CLK_RST)),
            mc: platform.registers(Location::new(0x7001_9000)),
            emc: emc(0),
            channels: [emc(0x3000), emc(0x4000)],
        }
    }

    const fn timer(&self) -> &P::Timer {
        &self.timer
    }
}

impl<P: Platform> TrainingHardware for TrainingDevices<P> {
    type Emc = P::Io<Emc>;

    fn clk_rst(&self) -> &impl Registers<ClkRst> {
        &self.clk_rst
    }

    fn mc(&self) -> &impl Registers<Mc> {
        &self.mc
    }

    fn emc(&self) -> &Self::Emc {
        &self.emc
    }

    fn emc_channel(&self, channel: usize) -> &Self::Emc {
        &self.channels[channel]
    }
}

/// What shows a picture.
pub struct DisplayDevices<P: Platform> {
    timer: P::Timer,
    cache: BpmpCache<P::Io<AvpCache>>,
    clk_rst: P::Io<ClkRst>,
    pmc: P::Io<Pmc>,
    apb_misc: P::Io<ApbMisc>,
    pinmux: P::Io<Pinmux>,
    gpio: P::Io<Gpio>,
    mipi_cal: P::Io<MipiCal>,
    dc: P::Io<Dc>,
    dsi: P::Io<Dsi>,
    i2c5: I2cController<P::Io<I2c>, P::Timer>,
}

impl<P: Platform> DisplayDevices<P> {
    pub fn new(platform: &P) -> Self {
        Self {
            timer: platform.timer(),
            cache: cache(platform),
            clk_rst: platform.registers(Location::new(CLK_RST)),
            pmc: platform.registers(Location::new(PMC)),
            apb_misc: platform.registers(Location::new(APB_MISC)),
            pinmux: platform.registers(Location::new(APB_MISC)),
            gpio: platform.registers(Location::new(0x6000_D000)),
            mipi_cal: platform.registers(Location::new(0x700E_3000)),
            dc: platform.registers(Location::new(0x5420_0000)),
            dsi: platform.registers(Location::new(0x5430_0000)),
            i2c5: I2cController::new(
                platform.registers(Location::new(0x7000_D000)),
                platform.timer(),
            ),
        }
    }

    const fn timer(&self) -> &P::Timer {
        &self.timer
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

/// What reads the SD card and the eMMC.
pub struct StorageDevices<P: Platform> {
    platform: P,
    timer: P::Timer,
    cache: BpmpCache<P::Io<AvpCache>>,
    soc: Soc,
}

impl<P: Platform> StorageDevices<P> {
    pub fn new(platform: P, soc_type: SocType) -> Self {
        Self {
            timer: platform.timer(),
            cache: cache(&platform),
            platform,
            soc: match soc_type {
                SocType::Mariko => Soc::Mariko,
                _ => Soc::Erista,
            },
        }
    }

    const fn timer(&self) -> &P::Timer {
        &self.timer
    }
}

impl<P: Platform> Environment for StorageDevices<P> {
    type Registers<B: Block> = P::Io<B>;

    fn registers<B: Block>(&self, location: ams_sdmmc::Location<B>) -> P::Io<B> {
        self.platform
            .registers(Location::new(location.address() as usize))
    }

    fn soc(&self) -> Soc {
        self.soc
    }
}
