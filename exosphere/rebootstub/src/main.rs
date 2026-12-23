// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the boot processor does when the console turns off or restarts.
//!
//! The monitor copies the program to IRAM and changes its second word, which
//! says what to do. After the reset, the boot ROM jumps to the program.

#![no_std]
#![no_main]

use core::arch::global_asm;
use core::panic::PanicInfo;

use ams_exo_boot::layout::{
    PHYSICAL_DEVICE_CLK_RST, PHYSICAL_DEVICE_FLOW_CONTROLLER, PHYSICAL_DEVICE_I2C5,
    PHYSICAL_DEVICE_TIMER,
};
use ams_exo_soc::clkrst::{ClockController, Device};
use ams_exo_soc::i2c::I2cController;
use ams_exo_soc::pmic::Pmic;
use ams_exo_soc::{SystemTimer, rtc};
use ams_reg::{Mmio, Registers};
use ams_tegra::State;
use ams_tegra::flow_ctlr::{self as flow, FlowCtlr, HaltCopEventsMode};

global_asm!(
    ".section .text.start, \"ax\"",
    ".arm",
    ".global _start",
    "_start:",
    "b 1f",
    // Zero turns the console off. Everything else starts the payload.
    "0: .word 1",
    "1: ldr r0, 0b",
    "cmp r0, #0",
    "ldreq sp, =0x40040000",
    "ldreq r0, ={power_off}",
    "bxeq r0",
    // The payload finds only this mark in the registers.
    "ldr r0, =0x52425430",
    "mov r1, #0",
    "mov r2, #0",
    "mov r3, #0",
    "mov r4, #0",
    "mov r5, #0",
    "mov r6, #0",
    "mov r7, #0",
    "mov r8, #0",
    "mov r9, #0",
    "mov r10, #0",
    "mov r11, #0",
    "mov r12, #0",
    "mov lr, #0",
    "ldr sp, =0x40010000",
    "ldr pc, =0x40010000",
    ".ltorg",
    power_off = sym power_off,
);

#[doc(alias = "PowerOff")]
extern "C" fn power_off() -> ! {
    // SAFETY: The main processor waits for the end, so only this program uses
    // devices. It creates each of them once.
    let timer = SystemTimer::new(unsafe { Mmio::new(PHYSICAL_DEVICE_TIMER.start() as usize) });
    // SAFETY: As above.
    let clocks =
        ClockController::new(unsafe { Mmio::new(PHYSICAL_DEVICE_CLK_RST.start() as usize) });
    // SAFETY: As above.
    let i2c5 = unsafe { Mmio::new(PHYSICAL_DEVICE_I2C5.start() as usize) };
    let i2c5 = I2cController::new(i2c5, &timer);

    clocks.enable(Device::I2c5);
    i2c5.initialize();
    rtc::stop_alarm(&i2c5);
    Pmic::new(&i2c5).power_off();
    halt()
}

/// Stops the boot processor.
#[doc(alias = "Halt")]
fn halt() -> ! {
    // SAFETY: Nothing else of this program uses the flow controller.
    let flow_controller: Mmio<FlowCtlr> =
        unsafe { Mmio::new(PHYSICAL_DEVICE_FLOW_CONTROLLER.start() as usize) };
    loop {
        flow_controller.write_fields(
            flow::HALT_COP_EVENTS,
            flow::HALT_COP_EVENTS_MODE.value(HaltCopEventsMode::FlowModeStop)
                | flow::HALT_COP_EVENTS_JTAG.value(State::Enabled),
        );
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    halt()
}
