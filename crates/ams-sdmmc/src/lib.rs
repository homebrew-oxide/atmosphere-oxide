// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Driver for the SD card, the eMMC and the controller of the game card slot.
//!
//! The driver has three layers. An [`Environment`] supplies registers, time,
//! cache maintenance and optionally interrupts. A [`Controller`] uses it to
//! drive one of the SDMMC controllers and implements [`HostController`]. The
//! devices ([`Mmc`], [`SdCard`] and [`GcAsic`]) work with any
//! [`HostController`].
//!
//! All functions that need exclusive access take `&mut self`. Programs with
//! threads put the device into a lock.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

mod clock_reset;
mod command;
mod controller;
#[cfg(target_has_atomic = "8")]
mod detector;
mod device;
mod device_registers;
mod environment;
mod gc_asic;
mod host;
mod logger;
mod mmc;
pub mod registers;
mod sd_card;
mod timeout;
mod types;

pub use command::{
    Buffer, Command, Completion, Response, ResponseType, Transfer, application_index, index,
};
pub use controller::{Controller, Instance};
#[cfg(target_has_atomic = "8")]
pub use detector::{
    DetectionHandler, DetectorEvent, DetectorSystem, DeviceDetector, SD_CARD_DEBOUNCE_MS,
};
pub use device::{Device, Kind};
pub use device_registers::{
    AccessMode, Csd, DeviceState, DeviceStatus, ExtendedCsd, MMC_EXTENDED_CSD_SIZE, MmcDeviceType,
    SD_CARD_SCR_SIZE, SD_CARD_SD_STATUS_SIZE, SD_CARD_SWITCH_FUNCTION_STATUS_SIZE, Scr, SdStatus,
    SwitchFunctionStatus,
};
pub use environment::{Environment, InterruptEvent, Location, RemovedEvent, Wakeup};
pub use gc_asic::{GC_ASIC_OPERATION_SIZE, GcAsic, GcAsicKind};
pub use host::HostController;
pub use logger::Logger;
pub use mmc::{MMC_WORK_BUFFER_SIZE, Mmc, MmcKind, MmcPartition, MmcSwitch};
pub use sd_card::{CardDetector, SD_CARD_WORK_BUFFER_SIZE, SdCard, SdCardKind, SwitchFunction};
pub use types::{
    BUFFER_ALIGNMENT, BusPower, BusWidth, DEVICE_CID_SIZE, DEVICE_CSD_SIZE, ErrorInfo, Port,
    SECTOR_SIZE, Soc, SpeedMode,
};
