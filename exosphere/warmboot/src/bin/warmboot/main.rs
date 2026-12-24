// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The warm boot firmware as a program.
//!
//! It starts with a header for the boot ROM. The header has no valid signature,
//! so the boot ROM starts the firmware only with the change that the monitor
//! makes before the sleep.

#![no_std]
#![no_main]

use core::arch::global_asm;
use core::panic::PanicInfo;
use core::{ptr, slice};

use ams_common::TargetFirmware;
use ams_exo_boot::layout::{
    MemoryRegion, PHYSICAL_DEVICE_APB_MISC, PHYSICAL_DEVICE_CLK_RST,
    PHYSICAL_DEVICE_EXCEPTION_VECTORS, PHYSICAL_DEVICE_FLOW_CONTROLLER, PHYSICAL_DEVICE_FUSES,
    PHYSICAL_DEVICE_GPIO, PHYSICAL_DEVICE_I2C5, PHYSICAL_DEVICE_MEMORY_CONTROLLER,
    PHYSICAL_DEVICE_PMC, PHYSICAL_DEVICE_SECURITY_ENGINE, PHYSICAL_DEVICE_SYSTEM,
    PHYSICAL_DEVICE_TIMER, PHYSICAL_DRAM_SECURE_DATA_STORE_TZRAM, PHYSICAL_TZRAM_NON_VOLATILE,
};
use ams_exo_se::SecurityEngine;
use ams_exo_soc::avp_cache::BpmpCache;
use ams_exo_soc::clkrst::ClockController;
use ams_exo_soc::fuse::Fuses;
use ams_exo_soc::i2c::I2cController;
use ams_exo_soc::pmc::PowerController;
use ams_exo_soc::{IdentityMemory, SystemTimer};
use ams_reg::{Block, Mmio, Registers};
use ams_tegra::avp_cache::{self, AvpCache};
use ams_tegra::flow_ctlr::{self as flow, FlowCtlr, HaltCopEventsMode};
use ams_tegra::{State, emc, mselect, pg_up, timer};
use exosphere_warmboot::{Devices, Metadata, Platform, reset};

global_asm!(
    ".section .text.start, \"ax\"",
    ".arm",
    ".word __total_size__, 0, 0, 0",
    // The modulus and the signature, each with padding.
    ".fill 0x40, 4, 0xFFFFFFFF",
    ".fill 4, 4, 0",
    ".fill 0x40, 4, 0xFFFFFFFF",
    ".fill 4, 4, 0",
    ".word __total_size__, _start, _start, __executable_size__",
    ".global _start",
    "_start:",
    "b 1f",
    // The boot loader writes the target firmware to the second word.
    "0: .ascii \"WBT0\"",
    ".word 0, 0, 0",
    "1: msr cpsr_f, #0xC0",
    "msr cpsr_cf, #0xD3",
    "ldr sp, =0x40013000",
    "ldr r0, 0b",
    "ldr r1, 0b + 4",
    "adr r2, 0b",
    "adr r3, 2f",
    "ldr r4, ={start}",
    "bx r4",
    "2: ldr sp, =0x40013000",
    "ldr r0, ={handle_exception}",
    "bx r0",
    ".ltorg",
    start = sym start,
    handle_exception = sym handle_exception,
);

struct BootProcessor;

static TIMER: SystemTimer<Mmio<timer::Timer>> = {
    // SAFETY: The program changes only the unit of the timer, before it uses it.
    SystemTimer::new(unsafe { Mmio::new(PHYSICAL_DEVICE_TIMER.start() as usize) })
};

impl Platform for BootProcessor {
    type Io<B: Block> = Mmio<B>;
    type Timer = &'static SystemTimer<Mmio<timer::Timer>>;
    type Memory = IdentityMemory<BpmpCache<Mmio<AvpCache>>>;
}

/// # Safety
///
/// `region` must have the registers of the block, and nothing else may use them.
unsafe fn device<B: Block>(region: MemoryRegion) -> Mmio<B> {
    // SAFETY: The caller promises this. There is no address translation.
    unsafe { Mmio::new(region.start() as usize) }
}

/// # Safety
///
/// Nothing else may use the memory.
unsafe fn memory(region: MemoryRegion) -> &'static mut [u8] {
    let start = ptr::with_exposed_provenance_mut(region.start() as usize);
    // SAFETY: The caller promises this. All bytes are valid.
    unsafe { slice::from_raw_parts_mut(start, region.size() as usize) }
}

#[doc(alias = "Start")]
extern "C" fn start(
    magic: u32,
    target_firmware: u32,
    metadata_address: usize,
    exception_handler: u32,
) -> ! {
    // SAFETY: There is no address translation. The main processor is off, so
    // only this program uses devices and memory. It creates each of them once.
    let cache = BpmpCache::new(unsafe { Mmio::new(avp_cache::PHYSICAL_ADDRESS) });
    // SAFETY: As above.
    let device_memory = unsafe { IdentityMemory::new(cache) };
    // SAFETY: As above.
    let engine = unsafe { device(PHYSICAL_DEVICE_SECURITY_ENGINE) };
    let mut devices = Devices::<BootProcessor> {
        timer: &TIMER,
        timer_registers: TIMER.registers(),
        // SAFETY: As above.
        clocks: ClockController::new(unsafe { device(PHYSICAL_DEVICE_CLK_RST) }),
        // SAFETY: As above.
        power: PowerController::new(unsafe { device(PHYSICAL_DEVICE_PMC) }),
        // SAFETY: As above.
        fuses: Fuses::new(unsafe { device(PHYSICAL_DEVICE_FUSES) }),
        // SAFETY: As above.
        i2c5: I2cController::new(unsafe { device(PHYSICAL_DEVICE_I2C5) }, &TIMER),
        // Only Erista needs the engine here, and it has no second one.
        engine: SecurityEngine::new(engine, None, device_memory),
        // SAFETY: As above.
        apb_misc: unsafe { device(PHYSICAL_DEVICE_APB_MISC) },
        // SAFETY: As above. The two blocks have no register in common.
        pinmux: unsafe { device(PHYSICAL_DEVICE_APB_MISC) },
        // SAFETY: As above.
        gpio: unsafe { device(PHYSICAL_DEVICE_GPIO) },
        // SAFETY: As above.
        flow: unsafe { device(PHYSICAL_DEVICE_FLOW_CONTROLLER) },
        // SAFETY: As above.
        system: unsafe { device(PHYSICAL_DEVICE_SYSTEM) },
        // SAFETY: As above.
        mselect: unsafe { Mmio::new(mselect::PHYSICAL_ADDRESS) },
        // SAFETY: As above.
        memory_controller: unsafe { device(PHYSICAL_DEVICE_MEMORY_CONTROLLER) },
        // SAFETY: As above.
        emc: unsafe { Mmio::new(emc::PHYSICAL_ADDRESS) },
        // SAFETY: As above.
        vectors: unsafe { device(PHYSICAL_DEVICE_EXCEPTION_VECTORS) },
        // SAFETY: As above.
        processor: unsafe { Mmio::new(pg_up::PHYSICAL_ADDRESS) },
        // SAFETY: As above.
        secure_memory: unsafe { memory(PHYSICAL_TZRAM_NON_VOLATILE) },
        // SAFETY: As above.
        encrypted_memory: unsafe { memory(PHYSICAL_DRAM_SECURE_DATA_STORE_TZRAM) },
    };
    let metadata = Metadata {
        magic,
        target_firmware: TargetFirmware::from_raw(target_firmware),
    };
    devices.wake_up(metadata, metadata_address, exception_handler);
    halt(&devices.flow)
}

/// Stops the boot processor.
fn halt(flow_controller: &Mmio<FlowCtlr>) -> ! {
    loop {
        flow_controller.write_fields(
            flow::HALT_COP_EVENTS,
            flow::HALT_COP_EVENTS_MODE.value(HaltCopEventsMode::FlowModeStop)
                | flow::HALT_COP_EVENTS_JTAG.value(State::Enabled),
        );
    }
}

extern "C" fn handle_exception() -> ! {
    // SAFETY: The rest of the program does not run any more.
    reset(&unsafe { device(PHYSICAL_DEVICE_PMC) });
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    handle_exception()
}
