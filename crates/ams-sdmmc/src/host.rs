// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_dd::DeviceVirtualAddress;
use ams_results::{Result, sdmmc};
use ams_util::Timer;

use crate::{BusPower, BusWidth, Command, Completion, SpeedMode, Transfer};

/// The controller on the other end of the bus from a device.
///
/// [`Controller`](crate::Controller) implements it for the hardware.
#[doc(alias = "IHostController")]
pub trait HostController: Timer {
    /// Whether the eMMC may run in HS400 mode.
    #[doc(alias = "AMS_SDMMC_ENABLE_MMC_HS400")]
    const ENABLE_MMC_HS400: bool = true;
    /// Whether SD cards may run in the UHS-I modes.
    #[doc(alias = "AMS_SDMMC_ENABLE_SD_UHS_I")]
    const ENABLE_SD_UHS_I: bool = true;

    fn initialize(&mut self);
    fn finalize(&mut self);

    /// Tells the controller the address that a buffer has for it.
    fn register_device_virtual_address(
        &mut self,
        buffer: usize,
        size: usize,
        address: DeviceVirtualAddress,
    );
    fn unregister_device_virtual_address(
        &mut self,
        buffer: usize,
        size: usize,
        address: DeviceVirtualAddress,
    );

    /// Turns on the controller and the bus.
    fn startup(
        &mut self,
        bus_power: BusPower,
        bus_width: BusWidth,
        speed_mode: SpeedMode,
        power_saving: bool,
    ) -> Result;
    fn shutdown(&mut self);
    fn put_to_sleep(&mut self);
    /// Restores what was configured before [`Self::put_to_sleep`].
    fn awaken(&mut self) -> Result;

    /// Lowers the bus to 1.8 V after the card agreed to it.
    fn switch_to_sdr12(&mut self) -> Result;

    #[doc(alias = "IsSupportedBusPower")]
    fn supports_bus_power(&self, bus_power: BusPower) -> bool;
    fn bus_power(&self) -> BusPower;

    #[doc(alias = "IsSupportedBusWidth")]
    fn supports_bus_width(&self, bus_width: BusWidth) -> bool;
    fn set_bus_width(&mut self, bus_width: BusWidth);
    fn bus_width(&self) -> BusWidth;

    fn set_speed_mode(&mut self, speed_mode: SpeedMode) -> Result;
    fn speed_mode(&self) -> SpeedMode;

    #[doc(alias = "GetDeviceClockFrequencyKHz")]
    fn device_clock_khz(&self) -> u32;

    /// Sets whether the clock stops between commands.
    fn set_power_saving(&mut self, enable: bool);
    #[doc(alias = "IsPowerSavingEnable")]
    fn is_power_saving(&self) -> bool;

    fn enable_device_clock(&mut self);
    fn disable_device_clock(&mut self);
    #[doc(alias = "IsDeviceClockEnable")]
    fn is_device_clock_enabled(&self) -> bool;

    #[doc(alias = "GetMaxTransferNumBlocks")]
    fn max_transfer_blocks(&self) -> u32;

    /// Sets the time without progress after which a transfer fails.
    #[doc(alias = "ChangeCheckTransferInterval")]
    fn set_check_transfer_interval(&mut self, ms: u32);
    #[doc(alias = "SetDefaultCheckTransferInterval")]
    fn reset_check_transfer_interval(&mut self);

    #[doc(alias = "GetLastResponse")]
    #[doc(alias = "GetLastStopTransmissionResponse")]
    fn issue_command(
        &mut self,
        command: &Command,
        transfer: Option<Transfer<'_>>,
    ) -> Result<Completion>;
    /// Ends a failed transfer and returns the device status.
    fn issue_stop_transmission_command(&mut self) -> Result<u32>;

    #[doc(alias = "IsSupportedTuning")]
    fn supports_tuning(&self) -> bool;
    /// Finds the best point in time to sample the data lines.
    #[doc(alias = "Tuning")]
    fn tune(&mut self, speed_mode: SpeedMode, command_index: u8) -> Result;
    fn save_tuning_status_for_hs400(&mut self);
    /// Returns the result of the last calibration of the drive strength.
    #[doc(alias = "GetInternalStatus")]
    fn internal_status(&self) -> Result;

    /// Whether the device was removed since [`Self::clear_removed`].
    fn is_removed(&self) -> bool {
        false
    }
    fn clear_removed(&mut self) {}

    fn check_removed(&self) -> Result {
        if self.is_removed() {
            return Err(sdmmc::DEVICE_REMOVED);
        }
        Ok(())
    }

    /// Waits for a number of clocks of the bus.
    fn wait_clocks(&self, clocks: u32) {
        self.wait_us((1000 * clocks).div_ceil(self.device_clock_khz()));
    }
}
