// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2018 naehrwert
// Copyright (c) 2018 CTCaer
// Copyright (c) 2019 Atmosphere-NX

//! What the SD card driver needs from the console.

use ams_common::TargetFirmware;
use ams_dd::{
    DataCache, IoMapping, IoRegion, PhysicalAddress, ProcessCache, ProcessCalls, ProcessMapping,
    map_registers,
};
use ams_emummc::FatalReason;
use ams_reg::{Block, FieldSet, Mmio, Register, RegisterValue, Registers, registers};
use ams_results::Result;
use ams_sdmmc::{Environment, Location, Soc};
use ams_svc_user as svc;
use ams_tegra::Switch;
use ams_tegra::clkrst::{
    CLK_SOURCE_I2C5, CLK_SOURCE_I2C5_I2C5_CLK_DIVISOR, CLK_SOURCE_I2C5_I2C5_CLK_SRC, ClkRst,
    Device, I2cClockSource,
};
use ams_util::Timer;

use crate::fatal::fatal;
use crate::monitor;

registers! {
    /// The controllers for general purpose pins.
    pub block Gpio: 0x1000;

    /// The levels of the pins of port E.
    GPIO_INPUT_E = 0x130;
}

/// The pin that turns on the SD card.
const SD_CARD_POWER_PIN: u32 = 1 << 4;

const CLOCK_RESET: PhysicalAddress = 0x6000_6000;
const GPIO: PhysicalAddress = 0x6000_D000;

/// The registers that the process has access to, by address and size.
const REGIONS: [(PhysicalAddress, usize); 5] = [
    (CLOCK_RESET, 0x1000),
    (GPIO, 0x1000),
    (0x700B_0000, 0x1000),
    (0x7000_D000, 0x1000),
    (0x7000_0000, 0x4000),
];

/// Only the secure monitor can access this page.
const PMC: PhysicalAddress = 0x7000_E400;

/// The calls that give access to registers.
#[derive(Clone, Copy, Debug)]
pub struct Kernel {
    firmware: TargetFirmware,
}

impl ProcessCalls for Kernel {
    fn firmware(&self) -> TargetFirmware {
        self.firmware
    }

    fn query_memory_mapping(&self, address: PhysicalAddress, size: u64) -> Result<(u64, u64)> {
        svc::query_memory_mapping(address, size)
    }

    fn legacy_query_io_mapping(&self, address: PhysicalAddress, size: u64) -> Result<u64> {
        svc::legacy_query_io_mapping(address, size)
    }

    fn read_write_register(&self, address: PhysicalAddress, mask: u32, value: u32) -> Result<u32> {
        // SAFETY: Only the queries of these calls are used.
        unsafe { svc::read_write_register(address, mask, value) }
    }

    fn read_write_secure_register(
        &self,
        address: PhysicalAddress,
        mask: u32,
        value: u32,
    ) -> Result<u32> {
        // SAFETY: Only the queries of these calls are used.
        unsafe { monitor::read_write_register(address, mask, value) }
    }
}

/// Registers that are mapped, or that the secure monitor accesses.
#[derive(Debug)]
pub enum Access<B> {
    Mapped(Mmio<B>),
    Monitor(MonitorRegisters),
}

/// The address of registers that only the secure monitor can access. All of
/// them have 32 bits.
#[derive(Debug)]
pub struct MonitorRegisters(PhysicalAddress);

impl MonitorRegisters {
    /// Changes the bits in `mask` and returns the old value.
    // Almost all registers are mapped, so the callers should not have the stack
    // frame that this needs.
    #[inline(never)]
    fn read_write<B: Block, T: RegisterValue>(
        &self,
        register: Register<B, T>,
        mask: u32,
        value: u32,
    ) -> u32 {
        assert!(size_of::<T>() == size_of::<u32>());
        let address = self.0 + register.offset() as u64;
        // SAFETY: `Console::registers` only makes this for the registers of the
        // power management that the driver uses.
        unsafe { monitor::read_write_register(address, mask, value) }
            .unwrap_or_else(|_| fatal(FatalReason::BadResult))
    }
}

impl<B: Block> Registers<B> for Access<B> {
    fn read<T: RegisterValue>(&self, register: Register<B, T>) -> T {
        match self {
            Self::Mapped(registers) => registers.read(register),
            Self::Monitor(registers) => T::from_u32(registers.read_write(register, 0, 0)),
        }
    }

    fn write<T: RegisterValue>(&self, register: Register<B, T>, value: T) {
        match self {
            Self::Mapped(registers) => registers.write(register, value),
            Self::Monitor(registers) => {
                registers.read_write(register, u32::MAX, value.low_u32());
            }
        }
    }

    /// Other processes use the registers behind the monitor too, so this is a
    /// single call.
    fn modify<T: RegisterValue>(&self, register: Register<B, T>, fields: FieldSet<B>) {
        match self {
            Self::Mapped(registers) => registers.modify(register, fields),
            Self::Monitor(registers) => {
                registers.read_write(register, fields.mask(), fields.bits());
            }
        }
    }
}

#[derive(Debug)]
pub struct Console {
    regions: [IoRegion; REGIONS.len()],
    soc: Soc,
    cache: ProcessCache,
}

impl Console {
    /// Finds the registers and the type of the console.
    pub fn new(firmware: TargetFirmware) -> Self {
        let kernel = Kernel { firmware };
        let regions = REGIONS.map(|(physical, size)| {
            let Some(virtual_address) = ProcessMapping(kernel).query(physical, size) else {
                fatal(if firmware >= TargetFirmware::V10_0_0 {
                    FatalReason::IoMapping
                } else {
                    FatalReason::IoMappingLegacy
                })
            };
            IoRegion {
                physical,
                virtual_address,
                size,
            }
        });
        let soc = match monitor::hardware_type() {
            Ok(0 | 1) => Soc::Erista,
            Ok(2..=5) => Soc::Mariko,
            Ok(_) => fatal(FatalReason::InvalidEnum),
            Err(_) => fatal(FatalReason::BadResult),
        };
        Self {
            regions,
            soc,
            // SAFETY: This is a user process on Horizon.
            cache: unsafe { ProcessCache::new() },
        }
    }

    fn mapped<B: Block>(&self, address: PhysicalAddress) -> Mmio<B> {
        // SAFETY: The callers in this file and the locations of the driver name
        // the right block for each address. The driver only gives controllers
        // the addresses of memory that was registered for them.
        unsafe { map_registers(self, address) }.expect("all registers of the driver are mapped")
    }

    /// Returns whether the SD card has power. The `boot` program turns it off
    /// some time after the start.
    #[doc(alias = "sdmmc_get_sd_power_enabled")]
    pub fn is_sd_card_powered(&self) -> bool {
        self.mapped::<Gpio>(GPIO).read(GPIO_INPUT_E) & SD_CARD_POWER_PIN != 0
    }

    /// Turns on the clock of the bus to the regulator for the SD card.
    #[doc(alias = "clock_enable_i2c5")]
    pub fn enable_regulator_bus(&self) {
        const I2C5: Device = Device::I2C5;

        let registers = self.mapped::<ClkRst>(CLOCK_RESET);
        let bank = I2C5.bank();
        registers.write_fields(bank.reset_set(), I2C5.value(Switch::Enable));
        registers.write_fields(bank.clock_clear(), I2C5.value(Switch::Enable));
        // The driver expects 19.2 MHz.
        registers.write_fields(
            CLK_SOURCE_I2C5,
            CLK_SOURCE_I2C5_I2C5_CLK_SRC.value(I2cClockSource::ClkM)
                | CLK_SOURCE_I2C5_I2C5_CLK_DIVISOR.value(0),
        );
        registers.write_fields(bank.clock_set(), I2C5.value(Switch::Enable));
        self.wait_us(2);
        registers.write_fields(bank.reset_clear(), I2C5.value(Switch::Enable));
    }
}

impl IoMapping for Console {
    // The functions of the driver are nested deeply and look up registers often.
    // Inlined, this would make all of their stack frames larger.
    #[inline(never)]
    fn query(&self, address: PhysicalAddress, size: usize) -> Option<usize> {
        self.regions.iter().find_map(|region| {
            let offset = usize::try_from(address.checked_sub(region.physical)?).ok()?;
            (offset + size <= region.size).then_some(region.virtual_address + offset)
        })
    }
}

// Every function with a system call saves 64 bytes of vector registers on the
// stack. As these are never inlined, that happens only once for each wait.
impl Timer for Console {
    #[doc(alias = "get_tmr_us")]
    #[inline(never)]
    fn now_us(&self) -> u32 {
        // The tick has 19.2 MHz.
        (svc::system_tick().cast_unsigned() * 5 / 96) as u32
    }

    #[doc(alias = "usleep")]
    #[doc(alias = "msleep")]
    #[inline(never)]
    fn wait_us(&self, us: u32) {
        const MIN_SLEEP_US: u32 = 100;

        if us >= MIN_SLEEP_US {
            svc::sleep_thread(i64::from(us) * 1000);
            return;
        }
        let start = self.now_us();
        while self.now_us().wrapping_sub(start) <= us {
            core::hint::spin_loop();
        }
    }
}

impl DataCache for Console {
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

impl Environment for Console {
    type Registers<B: Block> = Access<B>;

    const USE_DEVICE_VIRTUAL_ADDRESS: bool = true;

    fn registers<B: Block>(&self, location: Location<B>) -> Access<B> {
        let address = location.address();
        if address == PMC {
            Access::Monitor(MonitorRegisters(address))
        } else {
            Access::Mapped(self.mapped(address))
        }
    }

    fn soc(&self) -> Soc {
        self.soc
    }
}
