// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::marker::PhantomData;

use ams_dd::{DataCache, PhysicalAddress};
use ams_reg::{Block, Registers};
use ams_util::Timer;

use crate::Soc;

/// What the driver needs from the program that it is part of.
///
/// The constants select features and follow the build configuration of
/// upstream.
///
/// The [`Timer`] of user processes should sleep for waits from 100
/// microseconds.
#[doc(alias = "sdmmc_build_config")]
pub trait Environment: Timer + DataCache {
    /// Access to the registers of block `B`.
    type Registers<B: Block>: Registers<B>;

    /// Whether the controllers are behind the SMMU. If so, every buffer must be
    /// registered with its address there. Otherwise buffers must have the same
    /// physical and virtual address.
    #[doc(alias = "AMS_SDMMC_USE_DEVICE_VIRTUAL_ADDRESS")]
    const USE_DEVICE_VIRTUAL_ADDRESS: bool = false;
    #[doc(alias = "AMS_SDMMC_ENABLE_MMC_HS400")]
    const ENABLE_MMC_HS400: bool = true;
    #[doc(alias = "AMS_SDMMC_ENABLE_SD_UHS_I")]
    const ENABLE_SD_UHS_I: bool = true;
    /// Whether the driver sets up PLLC4. Without it the fast modes run at lower
    /// frequencies.
    #[doc(alias = "AMS_SDMMC_SET_PLLC4_BASE")]
    const SET_PLLC4_BASE: bool = true;

    /// Returns access to registers that the driver uses.
    ///
    /// The driver calls this often, so it should not search for the mapping
    /// with an expensive call.
    fn registers<B: Block>(&self, location: Location<B>) -> Self::Registers<B>;

    fn soc(&self) -> Soc;

    /// Returns the interrupt of the controller, or `None` to poll its
    /// registers.
    #[doc(alias = "AMS_SDMMC_USE_OS_EVENTS")]
    fn interrupt(&self) -> Option<&dyn InterruptEvent> {
        None
    }

    /// Returns the event that tells about the removal of the device, if it can
    /// be removed.
    fn removed_event(&self) -> Option<&dyn RemovedEvent> {
        None
    }
}

/// The place of a register block that the driver uses.
///
/// Only the driver creates these, so an [`Environment`] can rely on the address
/// and the type to belong together.
pub struct Location<B> {
    address: PhysicalAddress,
    marker: PhantomData<fn() -> B>,
}

impl<B: Block> Location<B> {
    pub(crate) const fn new(address: PhysicalAddress) -> Self {
        Self {
            address,
            marker: PhantomData,
        }
    }

    pub const fn address(self) -> PhysicalAddress {
        self.address
    }
}

impl<B> Clone for Location<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B> Copy for Location<B> {}

impl<B> fmt::Debug for Location<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Location({:#x})", self.address)
    }
}

/// The interrupt of one controller.
pub trait InterruptEvent {
    /// Waits for the interrupt, the removal of the device or the timeout.
    #[doc(alias = "WaitInterrupt")]
    fn wait(&self, timeout_ms: u32) -> Wakeup;

    /// Makes [`Self::wait`] wait for the next interrupt.
    #[doc(alias = "ClearInterrupt")]
    fn clear(&self);
}

/// The reason why waiting ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wakeup {
    Interrupt,
    Removed,
    Timeout,
}

/// An event that stays signaled from the removal of a device until it is
/// cleared.
///
/// The code that notices the removal signals it, also while a transfer runs.
#[doc(alias = "SignalGcRemovedEvent")]
#[doc(alias = "ClearGcRemovedEvent")]
pub trait RemovedEvent {
    fn is_signaled(&self) -> bool;
    fn clear(&self);
}
