// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ldr::ModuleInfo;
use ams_results::Result;
use ams_sf::Session;
use ams_sm::{ServiceManager, ServiceName};

use crate::interface::DebugMonitorInterfaceClient;

/// A session of `ro:dmnt`, for debuggers.
#[derive(Debug)]
pub struct DebugMonitor {
    client: DebugMonitorInterfaceClient<Session>,
}

impl DebugMonitor {
    pub fn open(services: &ServiceManager) -> Result<Self> {
        let session = services.get_service(ServiceName::new("ro:dmnt"))?;
        Session::new(session).map(Self::from_session)
    }

    /// Uses a session of the service that is already open.
    pub fn from_session(session: Session) -> Self {
        Self {
            client: session.into(),
        }
    }

    /// Writes the modules that a process loaded, and returns their number.
    #[doc(alias = "GetProcessModuleInfo")]
    pub fn process_modules(&self, modules: &mut [ModuleInfo], process_id: u64) -> Result<usize> {
        let count = self.client.get_process_module_info(modules, process_id)?;
        Ok((count as usize).min(modules.len()))
    }
}
