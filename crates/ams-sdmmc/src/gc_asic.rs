// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The controller of the game card slot.

use ams_results::Result;

use crate::device::Kind;
use crate::{
    Buffer, BusPower, BusWidth, Command, Device, DeviceState, DeviceStatus, HostController,
    ResponseType, SECTOR_SIZE, SpeedMode, Transfer, index,
};

pub const GC_ASIC_OPERATION_SIZE: usize = 0x40;

/// The controller of the game card slot.
#[doc(alias = "GcAsicDeviceAccessor")]
pub type GcAsic<'a, H> = Device<'a, H, GcAsicKind>;

/// The state of a [`GcAsic`].
#[derive(Debug)]
#[doc(alias = "GcAsicDevice")]
pub struct GcAsicKind(());

impl Kind for GcAsicKind {
    fn rca(&self) -> u16 {
        0
    }

    fn activate<H: HostController>(device: &mut GcAsic<'_, H>) -> Result {
        device.start().inspect_err(|_| device.host.shutdown())
    }

    /// # Panics
    ///
    /// Panics if the buffer is empty or too large for one command.
    fn transfer<H: HostController>(
        device: &mut GcAsic<'_, H>,
        sector: u32,
        buffer: Buffer<'_>,
    ) -> Result {
        let count = buffer.as_slice().len() / SECTOR_SIZE;
        assert!(count > 0);
        let done = device.transfer_once(sector, buffer)?;
        assert!(done as usize == count);
        Ok(())
    }

    fn restart<H: HostController>(_: &mut GcAsic<'_, H>) -> Result {
        unreachable!("transfers of the game card slot are not repeated")
    }

    fn speed_mode<H: HostController>(device: &mut GcAsic<'_, H>) -> Result<SpeedMode> {
        device.check_accessible()?;
        Ok(SpeedMode::GcAsicSpeed)
    }
}

impl<H: HostController> GcAsic<'_, H> {
    /// Creates a device that is turned off.
    pub const fn new(host: H) -> Self {
        Self::from_parts(host, GcAsicKind(()), &mut [])
    }

    #[doc(alias = "StartupGcAsicDevice")]
    fn start(&mut self) -> Result {
        self.host.startup(
            BusPower::V1_8,
            BusWidth::Bits8,
            SpeedMode::GcAsicSpeed,
            false,
        )?;
        self.host.wait_clocks(10);

        assert!(self.host.supports_tuning());
        self.host
            .tune(SpeedMode::GcAsicSpeed, index::SEND_TUNING_BLOCK_HS200)?;

        self.info.is_high_capacity = Some(false);
        self.info.capacity = Some(0);
        self.host.set_power_saving(true);
        Ok(())
    }

    #[doc(alias = "PutGcAsicToSleep")]
    pub fn put_to_sleep(&mut self) {
        if self.is_awake() {
            if self.is_host_in_use() {
                self.host.put_to_sleep();
            }
            self.set_awake(false);
        }
    }

    /// Continues after [`Self::put_to_sleep`].
    #[doc(alias = "AwakenGcAsic")]
    pub fn awaken(&mut self) -> Result {
        if self.is_awake() {
            return Ok(());
        }
        self.set_awake(true);
        if self.is_host_in_use() {
            self.host.awaken()?;
        }
        Ok(())
    }

    /// Sends an encrypted command for the game card.
    ///
    /// # Panics
    ///
    /// Panics if the operation is not aligned to
    /// [`BUFFER_ALIGNMENT`](crate::BUFFER_ALIGNMENT).
    #[doc(alias = "WriteGcAsicOperation")]
    pub fn write_operation(&mut self, operation: &[u8; GC_ASIC_OPERATION_SIZE]) -> Result {
        self.check_accessible()?;
        let command = Command::new(index::GC_ASIC_WRITE_OPERATION, 0, ResponseType::R1);
        let completion = self
            .host
            .issue_command(
                &command,
                Some(Transfer::single(Buffer::ToDevice(operation))),
            )
            .map_err(|error| self.stop_failed_transfer(error, DeviceStatus::empty()))?;
        self.check_status(DeviceStatus::from_bits_retain(completion.response.short()))?;
        self.check_transfer_state()
    }

    #[doc(alias = "FinishGcAsicOperation")]
    pub fn finish_operation(&mut self) -> Result {
        self.issue_simple(index::GC_ASIC_FINISH_OPERATION)
    }

    #[doc(alias = "AbortGcAsicOperation")]
    pub fn abort_operation(&mut self) -> Result {
        self.check_accessible()?;
        let status = self.host.issue_stop_transmission_command()?;
        self.check_status(DeviceStatus::from_bits_retain(status))
    }

    /// Tells the game card controller to sleep.
    #[doc(alias = "SleepGcAsic")]
    pub fn sleep(&mut self) -> Result {
        self.issue_simple(index::GC_ASIC_SLEEP)
    }

    #[doc(alias = "UpdateGcAsicKey")]
    pub fn update_key(&mut self) -> Result {
        self.issue_simple(index::GC_ASIC_UPDATE_KEY)
    }

    fn issue_simple(&mut self, index: u8) -> Result {
        self.check_accessible()?;
        self.issue_checked(
            &Command::with_busy(index, 0),
            Some(DeviceState::Tran),
            DeviceStatus::empty(),
        )?;
        self.check_transfer_state()
    }
}
