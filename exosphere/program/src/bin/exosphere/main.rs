// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The secure monitor as a program.
//!
//! The image has all parts of it. The loader puts them into IRAM and into the
//! TZRAM, and starts `exosphere_start`, which starts this program.

#![no_std]
#![no_main]

mod boot;
mod entry;
mod inputs;
mod memory;
mod platform;
mod sleep;

use core::arch::asm;
use core::mem::offset_of;
use core::panic::PanicInfo;
use core::ptr;

use ams_common::FatalErrorContext;
use ams_exo_arch::{
    SpinLock, SpinLockGuard, cache, core as cpu, read_register, translation, write_register,
};
use ams_exo_boot::layout::*;
use ams_exo_boot::{ConfigurationContext, VolatileData, stack};
use ams_exo_soc::clkrst::ClockController;
use ams_exo_soc::fuse::Fuses;
use ams_exo_soc::log::Log;
use ams_exo_soc::pinmux::Pins;
use ams_exo_soc::uart::SerialPorts;
use ams_reg::Mmio;
use ams_tegra::pmc::Pmc;
use ams_util::Timer;
use exosphere_program::cpu::system_registers::*;
use exosphere_program::mapping::Window;
use exosphere_program::platform::Platform;
use exosphere_program::smc::Arguments;
use exosphere_program::{Exit, Monitor, reboot_after_error};

use crate::platform::{Processor, TIMER, device, devices, engine, page_tables};

/// The first part of a page that also has a page table.
#[unsafe(link_section = ".bss.configuration")]
static mut CONFIGURATION: ConfigurationContext = inputs::zeroed();
const CONTEXT: *mut ConfigurationContext = &raw mut CONFIGURATION;

static MONITOR: SpinLock<Monitor<Processor>> = SpinLock::new(Monitor::new(
    Processor,
    // SAFETY: These are the devices of the only monitor. A core that restarts the
    // console after an error is the only one that uses others.
    unsafe { devices() },
    // SAFETY: Nothing else uses the variable.
    unsafe { &mut *CONTEXT },
    &inputs::CALL_KEYS_OR_ZEROS,
    inputs::PROGRAMS,
));

/// Goes on after the boot code, on the stack of core 3.
#[doc(alias = "UnmapBootCode")]
extern "C" fn finish_boot() -> ! {
    page_tables().unmap_boot_code();
    translation::synchronize();
    let random_cache =
        VIRTUAL_TZRAM_VOLATILE_DATA.start() as usize + offset_of!(VolatileData, random_cache);
    let random_cache = ptr::with_exposed_provenance_mut(random_cache);
    // SAFETY: The region is mapped. The boot code is gone, so its memory is free
    // for this, and only this function takes it.
    let random_cache = unsafe { &mut *random_cache };
    let mut monitor = MONITOR.lock();
    monitor.set_random_cache(random_cache);
    leave(monitor)
}

/// Goes on after a reset, on the stack that the cores share for that.
#[doc(alias = "StartWarmbootVirtual")]
extern "C" fn wake() -> ! {
    page_tables().unmap_physical_tzram();
    translation::synchronize();
    let mut monitor = MONITOR.lock();
    monitor.setup_after_reset();
    leave(monitor)
}

/// Starts the normal world on this core.
fn leave(mut monitor: SpinLockGuard<'_, Monitor<Processor>>) -> ! {
    let entry = monitor.take_entry_context();
    setup_lower_levels(
        monitor.counter_frequency(),
        monitor.is_serror_debug_enabled(),
    );
    drop(monitor);
    let stack = match stack::CORE_EXCEPTION.get(cpu::current()) {
        Some(stack) => *stack,
        None => stack::CORE3_SMC,
    };
    // SAFETY: The lock is open, and the stack belongs to this core.
    unsafe { entry::enter_lower_level(entry.argument, entry.address, stack) }
}

/// Gives the registers of EL2 and EL1 the values that the kernel starts with.
#[doc(alias = "SetupSecureEl2AndEl1SystemRegisters")]
#[doc(alias = "SetupNonSecureSystemRegisters")]
#[doc(alias = "SetupCpuSErrorDebug")]
fn setup_lower_levels(counter_frequency: u32, is_serror_debug_enabled: bool) {
    macro_rules! write_all {
        ($($name:ident = $value:expr;)*) => {$(
            // SAFETY: The registers are for the lower levels. In this one, they
            // only decide what traps into it.
            unsafe { write_register!($name, $value) };
        )*};
    }
    let scr = if is_serror_debug_enabled {
        SCR_EL3 & !SCR_EA
    } else {
        SCR_EL3
    };
    write_all! {
        actlr_el3 = ACTLR_EL2_EL3;
        actlr_el2 = ACTLR_EL2_EL3;
        hcr_el2 = HCR_EL2;
        dacr32_el2 = DACR32_EL2;
        sctlr_el1 = SCTLR_EL1;
        sctlr_el2 = SCTLR_EL2;
        cntfrq_el0 = counter_frequency.into();
        cnthctl_el2 = CNTHCTL_EL2;
        scr_el3 = scr;
    }
    cpu::synchronize_instructions();
}

extern "C" fn handle_call(call_type: u16, arguments: &mut Arguments) {
    let exit = MONITOR.lock().handle_call(call_type, arguments);
    if let Some(exit) = exit {
        do_not_return(exit);
    }
}

extern "C" fn handle_interrupt() {
    let exit = MONITOR.lock().handle_interrupt();
    if let Some(exit) = exit {
        do_not_return(exit);
    }
}

#[cold]
fn do_not_return(exit: Exit) -> ! {
    match exit {
        // SAFETY: The lock is open, and this stack has nothing that is still of
        // use.
        Exit::PowerOffCore => unsafe { entry::power_off() },
        // SAFETY: The lock is open. All other cores are off, and they do not need
        // their stacks any more. What follows does not fit below the call.
        Exit::Suspend => unsafe { entry::restart_on_common_stack(suspend) },
        Exit::RunFatalProgram => run_fatal_program(),
        Exit::Halt => cpu::halt(),
    }
}

/// Stores the monitor in DRAM and turns this core off, which is the last one.
#[doc(alias = "SaveSecureContextAndSuspend")]
extern "C" fn suspend() -> ! {
    // The core that wakes first finds the locks as they are now.
    //
    // SAFETY: No other core runs that could use the stack.
    unsafe { entry::release_common_stack() };
    cache::flush_data();
    // SAFETY: No other core runs, and this one has no other reference.
    let monitor = unsafe { &mut *MONITOR.as_ptr() };
    // SAFETY: As above.
    let mut memory = unsafe { sleep::Memory::new() };
    monitor.enter_sleep(&mut memory);
    // SAFETY: The state of the monitor is in DRAM.
    unsafe { entry::wait_for_power_off() }
}

/// Shows a fatal error on the screen. Only Mariko has the memory for the program
/// that does it.
#[doc(alias = "HandleMarikoFatalErrorInterrupt")]
fn run_fatal_program() -> ! {
    while !MONITOR.lock().have_all_cores_stopped() {
        TIMER.wait_us(100);
    }
    let mut monitor = MONITOR.lock();
    let window = Window::AtmosphereIram;
    monitor
        .platform
        .map(window, PHYSICAL_IRAM_FATAL_ERROR_CONTEXT.start());
    let target = VIRTUAL_TZRAM_MARIKO_PROGRAM_FATAL_ERROR_CONTEXT.start() as usize;
    let source = window.region().start() as usize;
    // SAFETY: The window is open, and the program for errors does not run yet.
    unsafe { memory::copy_words(target, source, size_of::<FatalErrorContext>()) };
    monitor.platform.unmap(window);

    page_tables().map_dram_for_fatal_program();
    translation::synchronize();

    let program = VIRTUAL_TZRAM_MARIKO_PROGRAM.start() as usize;
    // SAFETY: The boot code has loaded the program to this address. It takes
    // over the console and never comes back.
    let program: extern "C" fn() -> ! =
        unsafe { core::mem::transmute(ptr::with_exposed_provenance::<()>(program)) };
    program()
}

/// An exception came that the monitor has no handler for. It takes the keys
/// away and restarts the console.
#[doc(alias = "UnexpectedExceptionHandler")]
#[doc(alias = "ExceptionHandler")]
#[doc(alias = "AbortImpl")]
extern "C" fn report_exception() -> ! {
    // SAFETY: This only gets the address of a field.
    let secmon = unsafe { &raw const (*CONTEXT).secmon };
    // SAFETY: The variable always has a valid value. Another core can change it
    // now, but at worst this gives the wrong port.
    let secmon = unsafe { secmon.read_volatile() };
    // SAFETY: The console restarts, so nothing depends on these devices any more.
    let (ports, pins, clocks) = unsafe {
        (
            SerialPorts::new(device(VIRTUAL_DEVICE_UART), &TIMER),
            Pins::new(device(VIRTUAL_DEVICE_APB_MISC), device(VIRTUAL_DEVICE_GPIO)),
            ClockController::new(device(VIRTUAL_DEVICE_CLK_RST)),
        )
    };
    let mut log = Log::new(ports);
    // The kernel can have stopped the clock of the port. Without it, this core
    // would wait for the port forever.
    log.initialize(
        secmon.log_port(),
        secmon.log_baud_rate,
        secmon.is_log_inverted(),
        &pins,
        &clocks,
    );
    for (name, value) in [
        (b"\nException ", read_register!(esr_el3)),
        (b"\n       at ", read_register!(elr_el3)),
        (b"\n  address ", read_register!(far_el3)),
    ] {
        log.send_text(name);
        log.send_text(&hex(value));
    }
    log.send_text(b"\n");
    log.flush();
    // SAFETY: The console restarts, so nothing depends on the engine any more.
    let mut engine = unsafe { engine(false) };
    // SAFETY: As above.
    let fuses = Fuses::new(unsafe { device(VIRTUAL_DEVICE_FUSES) });
    // SAFETY: As above.
    let power: Mmio<Pmc> = unsafe { device(VIRTUAL_DEVICE_PMC) };
    reboot_after_error(&mut engine, &fuses, &power, &TIMER, cpu::current())
}

fn hex(value: u64) -> [u8; 16] {
    core::array::from_fn(|index| {
        let digit = value << (4 * index) >> 60;
        char::from_digit(digit as u32, 16).map_or(b'?', |digit| digit as u8)
    })
}

/// Only builds without `build-exosphere` get here. In the others, the compiler
/// writes the instruction in place of the call.
#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    // SAFETY: The exception goes to `report_exception`.
    unsafe { asm!("brk #1", options(noreturn)) }
}
