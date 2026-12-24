// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_dd::DeviceCode;
use ams_display::registers::dc::Dc;
use ams_display::registers::dsi::Dsi;
use ams_fs::Storage;
use ams_gpio::Pad;
use ams_i2c::Device;
use ams_pwm::Channel;
use ams_reg::Registers;
use ams_results::Result;
use ams_smc::HardwareType;
use ams_spl::BootReasonValue;
use ams_tegra::apb_misc::ApbMisc;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::gpio::Gpio;
use ams_tegra::mipi_cal::MipiCal;
use ams_tegra::pinmux::Pinmux;
use ams_tegra::pmc::Pmc;
use ams_wec::WakeController;

/// What the program needs from the console. The drivers behind it have to be ready.
pub trait Board {
    type Channel<'a>: Channel
    where
        Self: 'a;

    /// Lets the display controller read the frame buffer as long as it exists.
    type FrameBufferMapping;

    fn clk_rst(&self) -> &impl Registers<ClkRst>;
    fn pmc(&self) -> &impl Registers<Pmc>;
    fn apb_misc(&self) -> &impl Registers<ApbMisc>;
    fn pinmux(&self) -> &impl Registers<Pinmux>;
    fn gpio(&self) -> &impl Registers<Gpio>;
    fn mipi_cal(&self) -> &impl Registers<MipiCal>;
    fn dc(&self) -> &impl Registers<Dc>;
    fn dsi(&self) -> &impl Registers<Dsi>;

    /// Returns the controller for the events that wake the console.
    fn wake_controller(&self) -> &WakeController<impl Registers<Pmc>>;

    /// Returns how many frames the display controller has shown.
    fn frame_count(&self) -> u32;

    /// Opens a device on an I2C bus.
    fn open_device(&self, code: DeviceCode) -> Result<impl Device>;

    /// Opens a pin.
    fn open_pad(&self, code: DeviceCode) -> Result<impl Pad>;

    /// Opens a channel for pulse width modulation.
    fn open_channel(&self, code: DeviceCode) -> Result<Self::Channel<'_>>;

    fn map_frame_buffer(&self) -> Self::FrameBufferMapping;

    fn hardware_type(&self) -> HardwareType;

    /// Opens the partition of the internal storage with the calibration data.
    fn open_calibration(&self) -> Result<impl Storage>;

    fn is_recovery_boot(&self) -> bool;

    /// Returns the number of the UART for messages, counted from zero.
    fn log_port(&self) -> u8;

    /// Lets other programs know why the console started. This exists since 3.0.0.
    fn set_boot_reason(&self, value: BootReasonValue) -> Result;

    /// Repairs damaged boot images in the internal storage. Returns whether those for the normal
    /// start are new.
    fn repair_boot_images(&self) -> bool;

    /// Starts the payload for a reboot at once. Only the older generation of the processor can.
    fn reboot_to_payload(&self) -> !;
}
