// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Tasks of the service `nim`, which installs contents from the network.
//!
//! [`NetworkInstallManager`] has only what Atmosphère needs. It throws away downloads of system
//! updates.

#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

use ams_results::Result;
use ams_sf::{MapAlias, OutArray, Session, interface, values};
use ams_sm::{ServiceManager, ServiceName};
use ams_util::Uuid;
use bytemuck::{Pod, Zeroable};

/// Names a task that downloads a system update.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
#[repr(C, align(8))]
pub struct SystemUpdateTaskId([u8; 0x10]);

impl SystemUpdateTaskId {
    #[doc(alias = "InvalidSystemUpdateTaskId")]
    pub const INVALID: Self = Self([0; 0x10]);

    pub const fn new(uuid: Uuid) -> Self {
        Self(uuid.0)
    }

    pub const fn uuid(self) -> Uuid {
        Uuid(self.0)
    }

    pub fn is_valid(self) -> bool {
        self != Self::INVALID
    }
}

impl fmt::Debug for SystemUpdateTaskId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SystemUpdateTaskId({})", self.uuid())
    }
}

const _: () = {
    assert!(size_of::<SystemUpdateTaskId>() == 0x10);
    assert!(align_of::<SystemUpdateTaskId>() == 8);
};

values!(SystemUpdateTaskId);

interface! {
    /// Nintendo's service. This is a part of its commands.
    pub trait INetworkInstallManager(0) => NetworkInstallManagerClient {
        [1] fn destroy_system_update_task(&self, id: SystemUpdateTaskId) -> Result;
        /// Returns the number of IDs.
        [2] fn list_system_update_task(
            &self,
            ids: OutArray<'_, SystemUpdateTaskId, MapAlias>,
        ) -> Result<i32>;
    }
}

/// A session with the service `nim`.
#[derive(Debug)]
pub struct NetworkInstallManager(NetworkInstallManagerClient<Session>);

impl From<Session> for NetworkInstallManager {
    fn from(session: Session) -> Self {
        Self(session.into())
    }
}

impl NetworkInstallManager {
    #[doc(alias = "InitializeForNetworkInstallManager")]
    pub fn new(services: &ServiceManager) -> Result<Self> {
        let handle = services.get_service(ServiceName::new("nim"))?;
        Ok(Session::new(handle)?.into())
    }

    pub fn destroy_system_update_task(&self, id: SystemUpdateTaskId) -> Result {
        self.0.destroy_system_update_task(id)
    }

    /// Fills the start of `ids`, and returns how many there are.
    pub fn list_system_update_task(&self, ids: &mut [SystemUpdateTaskId]) -> Result<usize> {
        let capacity = ids.len();
        let count = self.0.list_system_update_task(ids)?;
        Ok(usize::try_from(count).unwrap_or(0).min(capacity))
    }
}
