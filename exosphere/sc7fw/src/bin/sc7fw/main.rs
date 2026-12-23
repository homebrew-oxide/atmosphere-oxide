// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The sleep firmware as a program.
//!
//! The monitor makes the boot processor start at the first instruction. All
//! exceptions go to the second one.

#![no_std]
#![no_main]

use core::arch::global_asm;
use core::hint;
use core::panic::PanicInfo;

use ams_exo_boot::layout::{
    MemoryRegion, PHYSICAL_DEVICE_FUSES, PHYSICAL_DEVICE_I2C5, PHYSICAL_DEVICE_PMC,
    PHYSICAL_DEVICE_TIMER,
};
use ams_exo_soc::SystemTimer;
use ams_exo_soc::fuse::Fuses;
use ams_exo_soc::i2c::I2cController;
use ams_reg::{Block, Mmio};
use ams_tegra::{avp_cache, emc, ictlr, timer};
use exosphere_sc7fw::{Devices, Platform, reset};

global_asm!(
    ".section .text.start, \"ax\"",
    ".arm",
    ".global _start",
    "_start:",
    "b 1f",
    "ldr r0, ={handle_exception}",
    "b 2f",
    "1: msr cpsr_cf, #0xD3",
    "ldr r0, ={start}",
    "2: ldr sp, =0x40005000",
    "bx r0",
    ".ltorg",
    start = sym start,
    handle_exception = sym handle_exception,
);

struct BootProcessor;

static TIMER: SystemTimer<Mmio<timer::Timer>> = {
    // SAFETY: The program only reads the timer.
    SystemTimer::new(unsafe { Mmio::new(PHYSICAL_DEVICE_TIMER.start() as usize) })
};

impl Platform for BootProcessor {
    type Io<B: Block> = Mmio<B>;
    type Timer = &'static SystemTimer<Mmio<timer::Timer>>;
}

/// # Safety
///
/// `region` must have the registers of the block, and nothing else may use them.
unsafe fn device<B: Block>(region: MemoryRegion) -> Mmio<B> {
    // SAFETY: The caller promises this. There is no address translation.
    unsafe { Mmio::new(region.start() as usize) }
}

#[doc(alias = "Main")]
extern "C" fn start() -> ! {
    // SAFETY: The main processor is off, so only this program uses devices. It
    // creates each of them once.
    let devices = Devices::<BootProcessor> {
        timer: &TIMER,
        // SAFETY: As above.
        cache: unsafe { Mmio::new(avp_cache::PHYSICAL_ADDRESS) },
        // SAFETY: As above.
        power: unsafe { device(PHYSICAL_DEVICE_PMC) },
        // SAFETY: As above.
        fuses: Fuses::new(unsafe { device(PHYSICAL_DEVICE_FUSES) }),
        // SAFETY: As above.
        i2c5: I2cController::new(unsafe { device(PHYSICAL_DEVICE_I2C5) }, &TIMER),
        // SAFETY: As above.
        interrupts: ictlr::PHYSICAL_ADDRESSES.map(|address| unsafe { Mmio::new(address) }),
        // SAFETY: As above.
        emc: unsafe { Mmio::new(emc::PHYSICAL_ADDRESS) },
        emc_channels: [
            // SAFETY: As above.
            unsafe { Mmio::new(emc::CHANNEL_0_PHYSICAL_ADDRESS) },
            // SAFETY: As above.
            unsafe { Mmio::new(emc::CHANNEL_1_PHYSICAL_ADDRESS) },
        ],
    };
    devices.enter_sleep();
    halt()
}

extern "C" fn handle_exception() -> ! {
    // SAFETY: The rest of the program does not run any more.
    reset(&unsafe { device(PHYSICAL_DEVICE_PMC) });
    halt()
}

fn halt() -> ! {
    loop {
        hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    handle_exception()
}
