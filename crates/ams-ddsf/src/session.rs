// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_os::Mutex;
use ams_results::{Result, ddsf};
use bitflags::bitflags;

bitflags! {
    /// What a session may do with a device.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct AccessMode: u32 {
        #[doc(alias = "AccessMode_Read")]
        const READ = 1 << 0;
        #[doc(alias = "AccessMode_Write")]
        const WRITE = 1 << 1;
        /// Others may write at the same time.
        #[doc(alias = "AccessMode_Shared")]
        const SHARED = 1 << 2;

        #[doc(alias = "AccessMode_ReadWrite")]
        const READ_WRITE = Self::READ.bits() | Self::WRITE.bits();
        #[doc(alias = "AccessMode_WriteShared")]
        const WRITE_SHARED = Self::WRITE.bits() | Self::SHARED.bits();
        #[doc(alias = "AccessMode_ReadWriteShared")]
        const READ_WRITE_SHARED = Self::READ_WRITE.bits() | Self::SHARED.bits();

        // Clients can send any bits.
        const _ = !0;
    }
}

/// Something that sessions can be opened to.
///
/// This is usually implemented for a reference to the state of the device, together with a reference
/// to what the driver needs to reach it.
#[doc(alias = "IDevice")]
pub trait Device {
    /// Whether a session that writes has to be the only one that does, unless it asks for
    /// [`AccessMode::SHARED`].
    #[doc(alias = "IsExclusiveWrite")]
    const EXCLUSIVE_WRITE: bool = false;

    fn sessions(&self) -> &SessionCount;

    /// Prepares the device before its first session opens.
    #[doc(alias = "InitializeDevice")]
    fn power_on(&self) -> Result {
        Ok(())
    }

    /// Shuts the device down after its last session is closed.
    #[doc(alias = "FinalizeDevice")]
    fn power_off(&self) {}
}

/// The number of sessions that a device has.
#[derive(Debug)]
pub struct SessionCount(Mutex<Counts>);

#[derive(Clone, Copy, Debug)]
struct Counts {
    open: u32,
    writers: u32,
}

impl SessionCount {
    pub const fn new() -> Self {
        Self(Mutex::new(Counts {
            open: 0,
            writers: 0,
        }))
    }

    #[doc(alias = "HasAnyOpenSession")]
    pub fn has_any(&self) -> bool {
        self.0.lock().open > 0
    }
}

impl Default for SessionCount {
    fn default() -> Self {
        Self::new()
    }
}

/// An open session to a device. Dropping it closes it.
#[doc(alias = "ISession")]
#[doc(alias = "CloseSession")]
pub struct Session<D: Device> {
    device: D,
    access_mode: AccessMode,
}

impl<D: Device> Session<D> {
    /// Opens a session, and powers the device on if it is the first one.
    ///
    /// Fails with [`ACCESS_MODE_DENIED`](ddsf::ACCESS_MODE_DENIED) if the device allows one writer
    /// only and already has one.
    #[doc(alias = "OpenSession")]
    pub fn open(device: D, access_mode: AccessMode) -> Result<Self> {
        let mut counts = device.sessions().0.lock();
        let writes = access_mode.contains(AccessMode::WRITE);
        let is_shared = access_mode.contains(AccessMode::SHARED);
        if D::EXCLUSIVE_WRITE && writes && !is_shared && counts.writers > 0 {
            return Err(ddsf::ACCESS_MODE_DENIED);
        }
        if counts.open == 0 {
            device.power_on()?;
        }
        counts.open += 1;
        counts.writers += u32::from(writes);
        drop(counts);
        Ok(Self {
            device,
            access_mode,
        })
    }

    #[doc(alias = "GetDevice")]
    pub const fn device(&self) -> &D {
        &self.device
    }

    #[doc(alias = "GetAccessMode")]
    pub const fn access_mode(&self) -> AccessMode {
        self.access_mode
    }

    /// Fails with [`PERMISSION_DENIED`](ddsf::PERMISSION_DENIED) unless the session was opened with
    /// all of `access_mode`.
    #[doc(alias = "CheckAccess")]
    pub fn check_access(&self, access_mode: AccessMode) -> Result {
        if self.access_mode.contains(access_mode) {
            Ok(())
        } else {
            Err(ddsf::PERMISSION_DENIED)
        }
    }
}

impl<D: Device> Drop for Session<D> {
    fn drop(&mut self) {
        let mut counts = self.device.sessions().0.lock();
        counts.open -= 1;
        counts.writers -= u32::from(self.access_mode.contains(AccessMode::WRITE));
        if counts.open == 0 {
            self.device.power_off();
        }
    }
}

impl<D: Device> fmt::Debug for Session<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("access_mode", &self.access_mode)
            .finish_non_exhaustive()
    }
}
