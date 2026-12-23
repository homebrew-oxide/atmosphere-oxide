// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The eMMC.

use ams_results::{Result, sdmmc};

use crate::device::{Info, Kind};
use crate::timeout::Timeout;
use crate::{
    Buffer, BusPower, BusWidth, Command, DEVICE_CID_SIZE, Device, DeviceState, DeviceStatus,
    ExtendedCsd, HostController, MMC_EXTENDED_CSD_SIZE, MmcDeviceType, ResponseType, SECTOR_SIZE,
    SpeedMode, index,
};

pub const MMC_WORK_BUFFER_SIZE: usize = MMC_EXTENDED_CSD_SIZE;

/// Writes have to start at multiples of this.
#[doc(alias = "MmcWriteSectorAlignment")]
const WRITE_SECTOR_ALIGNMENT: u32 = 16 * 1024 / SECTOR_SIZE as u32;

const OCR_CARD_POWER_UP_STATUS: u32 = 1 << 31;
const OCR_ACCESS_MODE_MASK: u32 = 3 << 29;
const OCR_ACCESS_MODE_SECTOR: u32 = 2 << 29;

/// The parts of the memory that can be selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MmcPartition {
    UserData = 0,
    BootPartition1 = 1,
    BootPartition2 = 2,
}

/// Arguments of the switch command, which changes the extended CSD.
///
/// The highest byte is the operation, followed by the index and the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
#[doc(alias = "CommandSwitch")]
pub enum MmcSwitch {
    SetBitsProductionStateAwarenessEnable = 0x0111_1000,
    ClearBitsAutoModeEnable = 0x0211_2000,
    WriteProductionStateAwarenessNormal = 0x0385_0000,
    WriteProductionStateAwarenessPreSolderingWrites = 0x0385_0100,
    WriteProductionStateAwarenessPreSolderingPostWrites = 0x0385_0200,
    SetBitsBkopsEnAutoEn = 0x01A3_0200,
    WriteBusWidth1Bit = 0x03B7_0000,
    WriteBusWidth4Bit = 0x03B7_0100,
    WriteBusWidth8Bit = 0x03B7_0200,
    WriteBusWidth8BitDdr = 0x03B7_0600,
    WriteHsTimingLegacySpeed = 0x03B9_0000,
    WriteHsTimingHighSpeed = 0x03B9_0100,
    WriteHsTimingHs200 = 0x03B9_0200,
    WriteHsTimingHs400 = 0x03B9_0300,
    WritePartitionAccessDefault = 0x03B3_0000,
    WritePartitionAccessRwBootPartition1 = 0x03B3_0100,
    WritePartitionAccessRwBootPartition2 = 0x03B3_0200,
}

/// The eMMC of the console.
#[doc(alias = "MmcDeviceAccessor")]
pub type Mmc<'a, H> = Device<'a, H, MmcKind>;

/// The state of an [`Mmc`].
#[derive(Debug)]
#[doc(alias = "MmcDevice")]
pub struct MmcKind {
    max_bus_width: BusWidth,
    max_speed_mode: SpeedMode,
    /// `None` after a failed switch.
    partition: Option<MmcPartition>,
}

impl Kind for MmcKind {
    const IS_MMC: bool = true;

    /// The host chooses the address of an eMMC.
    fn rca(&self) -> u16 {
        2
    }

    fn activate<H: HostController>(device: &mut Mmc<'_, H>) -> Result {
        let fastest = if H::ENABLE_MMC_HS400 {
            SpeedMode::MmcHs400
        } else {
            SpeedMode::MmcHighSpeed
        };
        let settings = [
            (BusWidth::Bits8, fastest),
            (BusWidth::Bits8, SpeedMode::MmcHighSpeed),
            (BusWidth::Bits1, SpeedMode::MmcHighSpeed),
        ];

        let mut result = Ok(());
        for (i, (bus_width, speed_mode)) in settings.into_iter().enumerate() {
            device.kind.max_bus_width = bus_width;
            device.kind.max_speed_mode = speed_mode;

            result = device.start();
            if result.is_ok() {
                if i != 0 {
                    device.log_startup(bus_width, speed_mode, result);
                    device.log_time();
                    device.errors.activation_error_corrections += 1;
                }
                return Ok(());
            }
            device.log_startup(bus_width, speed_mode, result);
            device.host.shutdown();
        }
        device.log_time();
        result
    }

    fn transfer<H: HostController>(
        device: &mut Mmc<'_, H>,
        sector: u32,
        buffer: Buffer<'_>,
    ) -> Result {
        let alignment = (!buffer.is_read()).then_some(WRITE_SECTOR_ALIGNMENT);
        if let Some(alignment) = alignment {
            assert!(sector.is_multiple_of(alignment));
        }
        device.transfer_all(sector, buffer, alignment)
    }

    fn restart<H: HostController>(device: &mut Mmc<'_, H>) -> Result {
        device.host.shutdown();
        let result = device.start();
        if result.is_err() {
            device.log_startup(
                device.kind.max_bus_width,
                device.kind.max_speed_mode,
                result,
            );
        }
        result
    }

    fn speed_mode<H: HostController>(device: &mut Mmc<'_, H>) -> Result<SpeedMode> {
        device.extended_csd()?.speed_mode()
    }
}

impl<'a, H: HostController> Mmc<'a, H> {
    /// Creates a device that is turned off.
    ///
    /// `work_buffer` needs at least [`MMC_WORK_BUFFER_SIZE`] bytes and the same
    /// alignment as other buffers. No other data should share its cache lines.
    ///
    /// # Panics
    ///
    /// Panics if `work_buffer` is too small.
    #[doc(alias = "SetMmcWorkBuffer")]
    pub const fn new(host: H, work_buffer: &'a mut [u8]) -> Self {
        assert!(work_buffer.len() >= MMC_WORK_BUFFER_SIZE);
        let kind = MmcKind {
            max_bus_width: BusWidth::Bits8,
            max_speed_mode: SpeedMode::MmcHs400,
            partition: None,
        };
        Self::from_parts(host, kind, work_buffer)
    }

    #[doc(alias = "PutMmcToSleep")]
    pub fn put_to_sleep(&mut self) {
        if self.is_awake() {
            self.set_awake(false);
            if self.is_host_in_use() {
                self.host.put_to_sleep();
            }
        }
    }

    /// Continues after [`Self::put_to_sleep`]. Failures go to the log only.
    #[doc(alias = "AwakenMmc")]
    pub fn awaken(&mut self) {
        if self.is_awake() {
            return;
        }
        if self.is_host_in_use()
            && let Err(error) = self.host.awaken()
        {
            self.log(format_args!("A:{:X}", error.raw()));
            self.log_time();
        }
        self.set_awake(true);
    }

    #[doc(alias = "SelectMmcPartition")]
    pub fn select_partition(&mut self, partition: MmcPartition) -> Result {
        self.check_accessible()?;
        self.kind.partition = None;
        self.switch(match partition {
            MmcPartition::UserData => MmcSwitch::WritePartitionAccessDefault,
            MmcPartition::BootPartition1 => MmcSwitch::WritePartitionAccessRwBootPartition1,
            MmcPartition::BootPartition2 => MmcSwitch::WritePartitionAccessRwBootPartition2,
        })?;
        self.check_transfer_state()?;
        self.kind.partition = Some(partition);
        Ok(())
    }

    /// Erases the selected partition.
    ///
    /// # Panics
    ///
    /// Panics if the last [`Self::select_partition`] failed.
    #[doc(alias = "EraseMmc")]
    pub fn erase(&mut self) -> Result {
        self.check_accessible()?;
        let capacity = match self.kind.partition.expect("no partition is selected") {
            MmcPartition::UserData => self.memory_capacity()?,
            MmcPartition::BootPartition1 | MmcPartition::BootPartition2 => {
                self.boot_partition_capacity()?
            }
        };

        let start = Command::new(index::ERASE_GROUP_START, self.address(0), ResponseType::R1);
        self.issue_checked(&start, None, DeviceStatus::empty())?;
        let end = Command::new(
            index::ERASE_GROUP_END,
            self.address(capacity - 1),
            ResponseType::R1,
        );
        self.issue_checked(&end, Some(DeviceState::Tran), DeviceStatus::empty())?;

        let mut timeout = Timeout::new(&self.host, 30_000);
        let erase = Command::new(index::ERASE, 0, ResponseType::R1);
        match self.issue_checked(&erase, Some(DeviceState::Tran), DeviceStatus::empty()) {
            // The erase can take longer than the usual timeouts.
            Ok(_)
            | Err(
                sdmmc::DATA_TIMEOUT_ERROR
                | sdmmc::COMMAND_COMPLETE_SOFTWARE_TIMEOUT
                | sdmmc::BUSY_SOFTWARE_TIMEOUT,
            ) => {}
            Err(error) => return Err(error),
        }

        loop {
            match self.check_transfer_state() {
                Ok(()) => break,
                Err(sdmmc::UNEXPECTED_DEVICE_STATE) => {}
                Err(error) => return Err(error),
            }
            if !timeout.update(&self.host) {
                return Err(sdmmc::MMC_ERASE_SOFTWARE_TIMEOUT);
            }
        }

        if self.kind.partition == Some(MmcPartition::UserData) && is_toshiba(&self.cid()?) {
            // The vendor accepts a failure here.
            let _ = self.reset_toshiba_production_state();
        }
        Ok(())
    }

    /// Returns the number of sectors of each boot partition.
    #[doc(alias = "GetMmcBootPartitionCapacity")]
    pub fn boot_partition_capacity(&mut self) -> Result<u32> {
        Ok(self.extended_csd()?.boot_partition_capacity())
    }

    #[doc(alias = "GetMmcExtendedCsd")]
    pub fn extended_csd(&mut self) -> Result<ExtendedCsd<'_>> {
        if self.csd()?.is_mmc_before_version_4() {
            return Err(sdmmc::MMC_NOT_SUPPORT_EXTENDED_CSD);
        }
        self.send_extended_csd()
    }

    fn send_extended_csd(&mut self) -> Result<ExtendedCsd<'_>> {
        self.read_to_work_buffer(index::SEND_EXT_CSD, 0)
            .map(ExtendedCsd)
    }

    fn switch(&mut self, switch: MmcSwitch) -> Result {
        let command = Command::with_busy(index::SWITCH, switch as u32);
        self.issue_checked(&command, None, DeviceStatus::empty())
            .map(drop)
    }

    fn switch_and_check(&mut self, switch: MmcSwitch) -> Result {
        self.switch(switch)?;
        self.check_transfer_state()
    }

    /// Leaves the special mode for data that is written before the chip is
    /// soldered. The vendor does this after an erase of Toshiba chips.
    #[doc(alias = "CancelToshibaMmcModel")]
    fn reset_toshiba_production_state(&mut self) -> Result {
        [
            MmcSwitch::SetBitsProductionStateAwarenessEnable,
            MmcSwitch::ClearBitsAutoModeEnable,
            MmcSwitch::WriteProductionStateAwarenessPreSolderingWrites,
            MmcSwitch::WriteProductionStateAwarenessPreSolderingPostWrites,
            MmcSwitch::WriteProductionStateAwarenessNormal,
        ]
        .into_iter()
        .try_for_each(|switch| self.switch_and_check(switch))
    }

    #[doc(alias = "StartupMmcDevice")]
    fn start(&mut self) -> Result {
        let bus_power = if self.host.supports_bus_power(BusPower::V1_8) {
            BusPower::V1_8
        } else {
            BusPower::V3_3
        };
        self.host.startup(
            bus_power,
            BusWidth::Bits1,
            SpeedMode::MmcIdentification,
            false,
        )?;
        self.host.wait_us(1000);
        self.host.wait_clocks(74);

        self.go_idle_state()?;
        self.kind.partition = Some(MmcPartition::UserData);

        self.change_to_ready_state(bus_power)?;
        let cid = self.all_send_cid()?;
        self.info.cid = Some(cid);

        let rca = u32::from(self.kind.rca()) << 16;
        let command = Command::new(index::SET_RELATIVE_ADDR, rca, ResponseType::R1);
        self.issue_checked(&command, None, DeviceStatus::empty())?;

        let csd = self.send_csd()?;
        self.info.csd = Some(csd);

        self.host.set_speed_mode(SpeedMode::MmcLegacySpeed)?;
        self.select_card()?;
        self.set_block_len_to_sector_size()?;

        // Older devices have neither the extended CSD nor the switch command.
        if csd.is_mmc_before_version_4() {
            self.info.capacity = Some(csd.legacy_capacity()?);
            return Ok(());
        }

        self.extend_bus_width()?;

        let extended_csd = self.send_extended_csd()?;
        let device_type = extended_csd.device_type();
        let has_background_operations = extended_csd.has_automatic_background_operations();
        self.info.capacity = Some(extended_csd.capacity());

        if is_toshiba(&cid) && !has_background_operations {
            // The device also works without them.
            let _ = self.switch_and_check(MmcSwitch::SetBitsBkopsEnAutoEn);
        }

        self.extend_bus_speed(device_type)?;
        self.host.set_power_saving(true);
        Ok(())
    }

    fn change_to_ready_state(&mut self, bus_power: BusPower) -> Result {
        let voltages = match bus_power {
            BusPower::V1_8 => 0x00_0080,
            _ => 0x03_F800,
        };
        let command = Command::new(
            index::SEND_OP_COND,
            OCR_ACCESS_MODE_SECTOR | voltages,
            ResponseType::R3,
        );

        let mut timeout = Timeout::new(&self.host, 1500);
        loop {
            let ocr = self.host.issue_command(&command, None)?.response.short();
            if ocr & OCR_CARD_POWER_UP_STATUS != 0 {
                self.info = Info {
                    ocr: Some(ocr),
                    is_high_capacity: Some(ocr & OCR_ACCESS_MODE_MASK == OCR_ACCESS_MODE_SECTOR),
                    ..self.info
                };
                return Ok(());
            }
            if !timeout.update(&self.host) {
                return Err(sdmmc::MMC_INITIALIZATION_SOFTWARE_TIMEOUT);
            }
            self.host.wait_us(1000);
        }
    }

    fn extend_bus_width(&mut self) -> Result {
        let max = self.kind.max_bus_width;
        let (width, switch) =
            if max == BusWidth::Bits8 && self.host.supports_bus_width(BusWidth::Bits8) {
                (BusWidth::Bits8, MmcSwitch::WriteBusWidth8Bit)
            } else if max != BusWidth::Bits1 && self.host.supports_bus_width(BusWidth::Bits4) {
                (BusWidth::Bits4, MmcSwitch::WriteBusWidth4Bit)
            } else {
                return Ok(());
            };

        self.switch_and_check(switch)?;
        self.host.set_bus_width(width);
        Ok(())
    }

    fn extend_bus_speed(&mut self, device_type: MmcDeviceType) -> Result {
        let max = self.kind.max_speed_mode;
        if self.host.supports_tuning() && self.host.bus_power() == BusPower::V1_8 {
            let width = self.host.bus_width();
            if width == BusWidth::Bits8
                && device_type.contains(MmcDeviceType::HS400_SDR_200_MHZ_1_8_V)
                && max == SpeedMode::MmcHs400
            {
                return self.change_to_hs400();
            }
            if width != BusWidth::Bits1
                && device_type.contains(MmcDeviceType::HS200_SDR_200_MHZ_1_8_V)
                && matches!(max, SpeedMode::MmcHs400 | SpeedMode::MmcHs200)
            {
                return self.change_to_hs200();
            }
        }

        if device_type.contains(MmcDeviceType::HIGH_SPEED_52_MHZ) {
            self.switch_and_check(MmcSwitch::WriteHsTimingHighSpeed)?;
            self.host.set_speed_mode(SpeedMode::MmcHighSpeed)?;
        }
        Ok(())
    }

    fn change_to_hs200(&mut self) -> Result {
        self.switch(MmcSwitch::WriteHsTimingHs200)?;
        self.host.set_speed_mode(SpeedMode::MmcHs200)?;
        self.host
            .tune(SpeedMode::MmcHs200, index::SEND_TUNING_BLOCK_HS200)?;
        self.check_transfer_state()
    }

    /// Tunes in HS200 mode, because HS400 has no tuning of its own.
    fn change_to_hs400(&mut self) -> Result {
        self.change_to_hs200()?;
        self.host.save_tuning_status_for_hs400();

        // The step from HS200 has to go over high speed. The status can be read
        // only after both sides changed.
        self.switch(MmcSwitch::WriteHsTimingHighSpeed)?;
        self.host.set_speed_mode(SpeedMode::MmcHighSpeed)?;
        self.check_transfer_state()?;

        self.switch(MmcSwitch::WriteBusWidth8BitDdr)?;
        self.switch(MmcSwitch::WriteHsTimingHs400)?;
        self.host.set_speed_mode(SpeedMode::MmcHs400)?;
        self.check_transfer_state()
    }
}

#[doc(alias = "IsToshibaMmc")]
fn is_toshiba(cid: &[u8; DEVICE_CID_SIZE]) -> bool {
    const MANUFACTURER_ID_TOSHIBA: u8 = 0x11;
    cid[14] == MANUFACTURER_ID_TOSHIBA
}
