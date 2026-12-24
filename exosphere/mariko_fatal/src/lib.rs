// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The program that shows fatal errors on Mariko consoles.
//!
//! Erista consoles restart into the boot loader for this. On Mariko the secure
//! monitor keeps this program in secure memory and starts it after a crash,
//! when all other cores have stopped. It saves a report on the SD card, writes
//! on the screen what happened and waits for the power button.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

#[allow(unsafe_code)]
pub mod device_page_table;
pub mod platform;
mod report;
mod sound;
#[cfg(test)]
#[path = "../../../crates/ams-fat/tests/support/mod.rs"]
mod test_images;
#[cfg(test)]
mod testing;

use core::fmt::Write;

use ams_common::FatalErrorContext;
use ams_display::{Display, FrameBuffer, LcdVendor, Stage, write_crash_report};
use ams_exo_boot::SecureMonitorConfiguration;
use ams_exo_soc::clkrst::{ClockController, Device};
use ams_exo_soc::i2c::I2cController;
use ams_exo_soc::log::Log;
use ams_exo_soc::pinmux::Pins;
use ams_exo_soc::pmic::Pmic;
use ams_exo_soc::uart::SerialPorts;
use ams_results::Result;
use ams_sdmmc::{Controller, Instance, SdCard};

use device_page_table::{Client, DeviceMemory, DeviceMmu, Table};
use platform::{DisplayDevices, Platform, StorageDevices};
use report::{BufferedDevice, save_report};
use sound::stop_sound;

/// Memory for the SD card.
#[derive(Debug)]
pub struct CardMemory {
    pub directory: Table,
    pub table: Table,
    /// The memory with both buffers, which the card finds at the address that
    /// the program uses.
    pub buffers: DeviceMemory,
    pub transfer_buffer: &'static mut [u8],
    pub work_buffer: &'static mut [u8],
}

/// Memory for the display.
#[derive(Debug)]
pub struct DisplayMemory {
    pub directory: Table,
    /// The memory with the frame buffer.
    pub buffer: DeviceMemory,
    pub frame_buffer: FrameBuffer,
}

/// Saves and shows the report. This returns when somebody presses the power
/// button, and then the caller must [`restart`] the console.
#[doc(alias = "Main")]
pub fn run<P: Platform>(
    platform: &P,
    configuration: &SecureMonitorConfiguration,
    report: &FatalErrorContext,
    card: CardMemory,
    display: DisplayMemory,
) {
    let clocks = ClockController::new(platform.registers(platform::CLK_RST));
    let pins = Pins::new(
        platform.registers(platform::PINMUX),
        platform.registers(platform::GPIO),
    );
    let ports = SerialPorts::new(platform.registers(platform::UART), platform.clone());
    let mut log = Log::new(ports);
    if let Some(port) = configuration.log_port() {
        let baud_rate = configuration.log_baud_rate;
        let is_inverted = configuration.is_log_inverted();
        log.initialize(port, baud_rate, is_inverted, &pins, &clocks);
    }
    log.send_text(b"Fatal start.\n");

    let mmu = DeviceMmu::new(
        platform.registers(platform::MEMORY_CONTROLLER),
        platform.clone(),
    );
    let saved = save_to_card(platform, &mmu, card, report);
    _ = match saved {
        Ok(()) => writeln!(log, "Saved the report {:016x}.", report.report_identifier),
        Err(error) => writeln!(log, "Failed to save the report: {:08x}", error.raw()),
    };

    let i2c = |location| I2cController::new(platform.registers(location), platform.clone());
    let (i2c1, i2c5) = (i2c(platform::I2C1), i2c(platform::I2C5));
    clocks.enable(Device::I2c1);
    clocks.enable(Device::I2c5);
    i2c1.initialize();
    i2c5.initialize();
    stop_sound(&i2c1, pins.gpio(), platform);

    let vendor = configuration.lcd_vendor;
    _ = writeln!(log, "Showing the report, LCD vendor {vendor:04x}.");
    show_report(platform, &mmu, configuration, display, report, saved);
    log.flush();

    let power = Pmic::new(&i2c5);
    while !power.is_power_button_pressed() {
        platform.wait_us(100);
    }
}

/// Restarts the console.
pub fn restart<P: Platform>(platform: &P) -> ! {
    let i2c5 = I2cController::new(platform.registers(platform::I2C5), platform.clone());
    Pmic::new(i2c5).shut_down(true, platform)
}

#[doc(alias = "InitializeSdCard")]
fn save_to_card<P: Platform>(
    platform: &P,
    mmu: &DeviceMmu<P::Io<ams_tegra::mc::Mc>, P>,
    memory: CardMemory,
    report: &FatalErrorContext,
) -> Result {
    mmu.attach_pages(
        Client::SdCard,
        memory.directory,
        memory.table,
        &memory.buffers,
    );
    let devices = StorageDevices::new(platform.clone());
    let controller = Controller::new(Instance::Sdmmc1, devices);
    let mut card = SdCard::new(controller, memory.work_buffer, None);
    card.initialize();
    card.activate()?;
    save_report(BufferedDevice::new(card, memory.transfer_buffer), report)
}

#[doc(alias = "ShowDisplay")]
fn show_report<P: Platform>(
    platform: &P,
    mmu: &DeviceMmu<P::Io<ams_tegra::mc::Mc>, P>,
    configuration: &SecureMonitorConfiguration,
    memory: DisplayMemory,
    report: &FatalErrorContext,
    saved: Result,
) {
    let mut display = Display::new(
        DisplayDevices::new(platform),
        configuration.hardware_type(),
        Stage::BootLoader,
        memory.frame_buffer,
    )
    .with_vendor(LcdVendor(configuration.lcd_vendor));
    // The system can have left it in any state.
    display.cut_power();
    display.frame_buffer_mut().clear();
    mmu.attach_large_pages(Client::Display, memory.directory, &memory.buffer);
    display.initialize();
    _ = write_crash_report(&mut display.console(), report, saved);
    display.flush();
    display.show(100);
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use ams_display::PIXEL_COUNT;
    use ams_exo_mock::Event;
    use ams_exo_soc::fuse::{HardwareState, HardwareType};
    use ams_exo_soc::uart::LSR;
    use ams_tegra::i2c;
    use bytemuck::Zeroable;

    use super::*;
    use crate::testing::TestPlatform;

    fn table(address: u64) -> Table {
        // SAFETY: There is no memory controller in tests.
        unsafe { Table::new(Box::leak(Box::new([0; 0x400])), address) }
    }

    fn memory(device_address: u64, address: u64, size: u64) -> DeviceMemory {
        // SAFETY: As above.
        unsafe { DeviceMemory::new(device_address, address, size) }
    }

    /// Runs on a console whose SD card slot is empty. Returns the platform and
    /// a view of the frame buffer.
    fn run_without_card(hardware_type: HardwareType) -> (TestPlatform, &'static [u32]) {
        let platform = TestPlatform::new();
        platform.registers(platform::UART).preset(LSR, 0x40);
        for location in [platform::I2C1, platform::I2C5] {
            let registers = platform.registers(location);
            registers.on_write(i2c::CONFIG_LOAD, |_| 0);
        }
        // The user waits a moment before the button is pressed.
        let registers = platform.registers(platform::I2C5);
        let queries = std::cell::Cell::new(0);
        registers.on_write(i2c::I2C_CMD_DATA1, move |value| match value {
            0x15 => {
                queries.set(queries.get() + 1);
                if queries.get() < 3 { 0 } else { 1 << 2 }
            }
            _ => value,
        });

        let card = CardMemory {
            directory: table(0x8001_E000),
            table: table(0x8001_F000),
            buffers: memory(0x1_F010_0000, 0x8001_0000, 0xC000),
            transfer_buffer: vec![0; 0xB000].leak(),
            work_buffer: vec![0; 0x1000].leak(),
        };
        let pixels: &'static mut [u32; PIXEL_COUNT] =
            vec![0xFFFF_FFFF; PIXEL_COUNT].leak().try_into().unwrap();
        let view: *const [u32; PIXEL_COUNT] = pixels;
        let display = DisplayMemory {
            directory: table(0x8001_C000),
            buffer: memory(0xC000_0000, 0xC000_0000, 0x40_0000),
            // SAFETY: There is no display controller in tests.
            frame_buffer: unsafe { FrameBuffer::new(pixels, 0xC000_0000) },
        };

        let mut configuration = SecureMonitorConfiguration::default();
        configuration.set_fuse_info(hardware_type, HardwareState::Production);
        configuration.lcd_vendor = 0x0F20;
        let report = FatalErrorContext {
            magic: FatalErrorContext::MAGIC,
            error_desc: 0x101,
            report_identifier: 0x12AB,
            ..Zeroable::zeroed()
        };
        run(&platform, &configuration, &report, card, display);
        // SAFETY: The memory is never freed, and the program has ended.
        (platform, unsafe { &*view })
    }

    #[test]
    fn shows_the_report_even_without_a_card() {
        for hardware_type in [HardwareType::Iowa, HardwareType::Aula] {
            let (platform, pixels) = run_without_card(hardware_type);
            let events = platform.bus.take();
            let position = |wanted: Event| {
                let position = events.iter().position(|event| *event == wanted);
                position.unwrap_or_else(|| panic!("{wanted:x?} is missing"))
            };

            // The card, the sound and the display use new address spaces and
            // come in this order.
            let card = position(Event::Write("mc", 0xA94, 0x8101_0101));
            let sound = position(Event::Write("gpio", 0x604, 1 << 4));
            let display = position(Event::Write("mc", 0x240, 0x8202_0202));
            assert!(card < sound && sound < display);
            let is_display = |event: &Event| matches!(event, Event::Write("dc", ..));
            assert!(events.iter().position(is_display).unwrap() > display);

            // After the screen is on, there are only the looks at the button.
            let is_button = |event: &&Event| {
                matches!(
                    event,
                    Event::Write("i2c5" | "uart", ..) | Event::Wait(1 | 100)
                )
            };
            let looks = events.iter().rev().take_while(is_button);
            let waits = looks.filter(|event| **event == Event::Wait(100));
            assert_eq!(waits.count(), 2);

            let text = events.iter().filter_map(|event| match event {
                Event::Write("uart", 0, byte @ 1..) => Some(char::from(*byte as u8)),
                _ => None,
            });
            let text: String = text.collect();
            let lines: Vec<&str> = text.lines().collect();
            // The byte before it is the divisor for the baud rate.
            assert!(lines[0].ends_with("Fatal start."), "{text}");
            assert!(
                lines[1].starts_with("Failed to save the report: "),
                "{text}"
            );
            assert_eq!(lines[2], "Showing the report, LCD vendor 0f20.");

            let lit = pixels.iter().filter(|pixel| **pixel != 0).count();
            assert!((1000..PIXEL_COUNT / 10).contains(&lit), "{lit} pixels");
        }
    }

    #[test]
    #[should_panic(expected = "shutdown failed")]
    fn restarts_the_console() {
        let platform = TestPlatform::new();
        let registers = platform.registers(platform::I2C5);
        registers.on_write(i2c::CONFIG_LOAD, |_| 0);
        restart(&platform);
    }
}
