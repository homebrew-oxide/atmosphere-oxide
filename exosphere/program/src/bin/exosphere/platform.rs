// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The processor, the memory and the devices as the monitor finds them.

use core::arch::asm;
use core::ptr;
use core::sync::atomic::AtomicU64;

use ams_dd::{CpuCache, DataCache};
use ams_exo_arch::core as cpu;
use ams_exo_arch::{cache, read_register, translation, write_register};
use ams_exo_boot::layout::*;
use ams_exo_boot::page_table::PAGE_SIZE;
use ams_exo_se::{DeviceList, SecurityEngine};
use ams_exo_soc::actmon::BpmpMonitor;
use ams_exo_soc::clkrst::ClockController;
use ams_exo_soc::flow::FlowController;
use ams_exo_soc::fuse::Fuses;
use ams_exo_soc::gic::InterruptController;
use ams_exo_soc::i2c::I2cController;
use ams_exo_soc::log::Log;
use ams_exo_soc::pinmux::Pins;
use ams_exo_soc::pmc::PowerController;
use ams_exo_soc::uart::SerialPorts;
use ams_exo_soc::{DmaMemory, SystemTimer};
use ams_reg::{Block, Mmio};
use ams_tegra::timer;
use exosphere_program::cpu::DebugRegisters;
use exosphere_program::mapping::Window;
use exosphere_program::page_tables::PageTables;
use exosphere_program::platform::{Devices, Platform};

/// Returns the registers of a device.
///
/// # Safety
///
/// The region must have the registers of `B`. The caller must be the only one
/// who uses them, or all users must get along with each other.
pub const unsafe fn device<B: Block>(region: MemoryRegion) -> Mmio<B> {
    // SAFETY: The regions of the layout are mapped as long as the monitor runs.
    unsafe { Mmio::new(region.start() as usize) }
}

pub static TIMER: SystemTimer<Mmio<timer::Timer>> =
    // SAFETY: Drivers only read the counter. The watchdogs belong to the monitor,
    // which has a lock, and to a core that restarts the console.
    SystemTimer::new(unsafe { device(VIRTUAL_DEVICE_TIMER) });

pub type MonitorEngine =
    SecurityEngine<Mmio<ams_exo_se::registers::SecurityEngineBlock>, MonitorMemory>;

/// # Safety
///
/// There must be no other driver of the engine.
pub const unsafe fn engine(is_mariko: bool) -> MonitorEngine {
    // SAFETY: The caller promises that this is the only driver.
    let first = unsafe { device(VIRTUAL_DEVICE_SECURITY_ENGINE) };
    let second = if is_mariko {
        // SAFETY: As above.
        Some(unsafe { device(VIRTUAL_DEVICE_SECURITY_ENGINE2) })
    } else {
        None
    };
    SecurityEngine::new(first, second, MonitorMemory)
}

/// Returns the devices as they are on Erista.
///
/// # Safety
///
/// The result must be the only one in use.
pub const unsafe fn devices() -> Devices<Processor> {
    macro_rules! device {
        ($region:ident) => {
            // SAFETY: These are the registers that the driver expects, and the
            // caller promises that there is no other driver. The monitor has the
            // same trust in its drivers as in itself.
            unsafe { device($region) }
        };
    }
    Devices {
        timer: &TIMER,
        // SAFETY: The caller promises that there is no other driver.
        engine: unsafe { engine(false) },
        fuses: Fuses::new(device!(VIRTUAL_DEVICE_FUSES)),
        power: PowerController::new(device!(VIRTUAL_DEVICE_PMC)),
        clocks: ClockController::new(device!(VIRTUAL_DEVICE_CLK_RST)),
        flow: FlowController::new(device!(VIRTUAL_DEVICE_FLOW_CONTROLLER)),
        interrupts: InterruptController::new(
            device!(VIRTUAL_DEVICE_GIC_DISTRIBUTOR),
            device!(VIRTUAL_DEVICE_GIC_CPU_INTERFACE),
        ),
        pins: Pins::new(
            device!(VIRTUAL_DEVICE_APB_MISC),
            device!(VIRTUAL_DEVICE_GPIO),
        ),
        log: Log::new(SerialPorts::new(device!(VIRTUAL_DEVICE_UART), &TIMER)),
        activity: BpmpMonitor::new(device!(VIRTUAL_DEVICE_ACTIVITY_MONITOR)),
        i2c1: I2cController::new(device!(VIRTUAL_DEVICE_I2C1), &TIMER),
        i2c5: I2cController::new(device!(VIRTUAL_DEVICE_I2C5), &TIMER),
        memory_controller: device!(VIRTUAL_DEVICE_MEMORY_CONTROLLER),
        memory_controller0: device!(VIRTUAL_DEVICE_MEMORY_CONTROLLER0),
        memory_controller1: device!(VIRTUAL_DEVICE_MEMORY_CONTROLLER1),
        apb_misc: device!(VIRTUAL_DEVICE_APB_MISC),
        bus: device!(VIRTUAL_DEVICE_SYSTEM),
        vectors: device!(VIRTUAL_DEVICE_EXCEPTION_VECTORS),
        secure_boot: device!(VIRTUAL_DEVICE_SYSTEM),
        system_counter: device!(VIRTUAL_DEVICE_SYS_CTR0),
    }
}

pub fn page_tables() -> PageTables<'static> {
    let l1 = ptr::with_exposed_provenance::<[AtomicU64; 8]>(
        VIRTUAL_TZRAM_L1_PAGE_TABLE.start() as usize
    );
    let l2_l3 = ptr::with_exposed_provenance::<[AtomicU64; 512]>(
        VIRTUAL_TZRAM_L2L3_PAGE_TABLE.start() as usize,
    );
    // SAFETY: The table is there as long as the monitor runs, and Rust code only
    // uses it like this.
    let l1 = unsafe { &*l1 };
    // SAFETY: As above.
    let l2_l3 = unsafe { &*l2_l3 };
    PageTables::new(l1, l2_l3)
}

/// The address space of the monitor, as devices see it.
#[derive(Clone, Copy, Debug)]
pub struct MonitorMemory;

impl DataCache for MonitorMemory {
    fn store(&self, buffer: &[u8]) {
        CpuCache.store(buffer);
    }

    fn flush(&self, buffer: &[u8]) {
        CpuCache.flush(buffer);
    }

    fn invalidate(&self, buffer: &mut [u8]) {
        CpuCache.invalidate(buffer);
    }
}

// SAFETY: The processor itself translates the address. The monitor has no
// buffers that cross into another region, and regions are contiguous.
unsafe impl DmaMemory for MonitorMemory {
    fn address(&self, buffer: *const u8) -> u64 {
        const IS_FAULT: u64 = 1 << 0;
        const FRAME: u64 = 0xFFFF_FFFF_F000;
        // The normal world can be between its own use of these two instructions.
        let saved = read_register!(par_el1);
        // SAFETY: This only looks the address up.
        unsafe { asm!("at s1e3r, {}", in(reg) buffer, options(nostack, preserves_flags)) };
        cpu::synchronize_instructions();
        let result = read_register!(par_el1);
        // SAFETY: The register has no effect on the monitor.
        unsafe { write_register!(par_el1, saved) };
        assert!(result & IS_FAULT == 0, "buffer is not mapped");
        (result & FRAME) + buffer.addr() as u64 % PAGE_SIZE
    }

    fn synchronize(&self) {
        cpu::synchronize_shared_data();
    }
}

#[derive(Debug)]
pub struct Processor;

/// Reads or writes the debug registers, with their names in [`DebugRegisters`].
macro_rules! for_debug_registers {
    ($action:ident) => {
        $action! {
            osdtrrx_el1 osdtrtx_el1 mdscr_el1 oseccr_el1 mdccint_el1 dbgclaimclr_el1
            dbgvcr32_el2 sder32_el3 mdcr_el2 mdcr_el3 spsr_el3
        }
    };
}

impl Platform for Processor {
    type Io<B: Block> = Mmio<B>;
    type Memory = MonitorMemory;
    type Timer = &'static SystemTimer<Mmio<timer::Timer>>;

    fn current_core(&self) -> usize {
        cpu::current()
    }

    fn is_jtag_enabled(&self) -> bool {
        cpu::is_jtag_enabled()
    }

    fn lock_debug_registers(&mut self) -> DebugRegisters {
        // SAFETY: This keeps debuggers from changing the registers.
        unsafe { write_register!(oslar_el1, 1) };
        cpu::synchronize_instructions();
        macro_rules! read {
            ($($name:ident)*) => {
                DebugRegisters { $($name: read_register!($name) as u32),* }
            };
        }
        for_debug_registers!(read)
    }

    fn set_debug_registers(&mut self, registers: &DebugRegisters) {
        macro_rules! write {
            ($($name:ident)*) => {$(
                // SAFETY: The values are from the same registers. No debug event
                // of EL3 is on.
                unsafe { write_register!($name, registers.$name.into()) };
            )*};
        }
        for_debug_registers!(write);
        cpu::synchronize_instructions();
    }

    fn map(&mut self, window: Window, address: u64) {
        page_tables().open_window(window, address);
        translation::synchronize_page(window.region().start());
    }

    fn unmap(&mut self, window: Window) {
        let start = window.region().start();
        cache::flush_range(start as usize, PAGE_SIZE as usize);
        page_tables().close_window(window);
        translation::synchronize_page(start);
    }

    fn read(&self, window: Window, offset: usize, output: &mut [u8]) {
        let source = page_pointer(window, offset, output.len());
        for (index, byte) in output.iter_mut().enumerate() {
            // SAFETY: The page is mapped, and the range is in it. The normal world
            // can change it at any time, which volatile accesses allow.
            *byte = unsafe { source.wrapping_add(index).read_volatile() };
        }
    }

    fn write(&mut self, window: Window, offset: usize, input: &[u8]) {
        let target = page_pointer(window, offset, input.len());
        for (index, byte) in input.iter().enumerate() {
            // SAFETY: As for `read`.
            unsafe { target.wrapping_add(index).write_volatile(*byte) };
        }
    }

    fn device_list(&self, address: u32) -> DeviceList {
        // SAFETY: The list and its buffers belong to the normal world, so there
        // is no Rust code of the monitor that uses them.
        unsafe { DeviceList::new(address) }
    }
}

fn page_pointer(window: Window, offset: usize, size: usize) -> *mut u8 {
    assert!(offset + size <= PAGE_SIZE as usize, "range leaves the page");
    ptr::with_exposed_provenance_mut(window.region().start() as usize + offset)
}
