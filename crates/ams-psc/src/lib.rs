// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Client of the service that puts the console to sleep and wakes it up.
//!
//! A [`PmModule`] gets a request before every change, and acknowledges it when it is ready:
//!
//! ```no_run
//! use ams_os::ClearMode;
//! use ams_psc::{PmModule, PmModuleId, PmState};
//! use ams_sm::ServiceManager;
//!
//! # fn main() -> ams_sf::Result {
//! let services = ServiceManager::open()?;
//! let dependencies = [PmModuleId::GPIO];
//! let module = PmModule::open(&services, PmModuleId::USB, &dependencies, ClearMode::Auto)?;
//! loop {
//!     module.event().wait();
//!     let (state, _flags) = module.request()?;
//!     if state == PmState::SLEEP_READY {
//!         // Turn the device off.
//!     }
//!     module.acknowledge(state)?;
//! }
//! # }
//! ```

#![no_std]
#![forbid(unsafe_code)]

mod interface;
mod types;

use ams_os::{ClearMode, KernelEvent, target_firmware};
use ams_results::{sf, svc};
use ams_sf::{Result, Session, TargetFirmware};
use ams_sm::{ServiceManager, ServiceName};

pub use interface::{IPmModule, IPmService, PmModuleClient, PmServiceClient};
pub use types::{MAX_DEPENDENCY_LEVELS, PmModuleId, PmState};

const SERVICE_NAME: ServiceName = ServiceName::new("psc:m");

/// A part of the system that prepares for sleep.
#[derive(Debug)]
pub struct PmModule {
    id: PmModuleId,
    module: PmModuleClient<Session>,
    event: KernelEvent,
}

impl PmModule {
    /// Registers a module, which needs the modules in `dependencies`.
    #[doc(alias = "Initialize")]
    #[doc(alias = "pscmGetPmModule")]
    pub fn open(
        services: &ServiceManager,
        id: PmModuleId,
        dependencies: &[PmModuleId],
        clear_mode: ClearMode,
    ) -> Result<Self> {
        let service = PmServiceClient::from(Session::new(services.get_service(SERVICE_NAME)?)?);
        let module = service.initialize()?.ok_or(sf::PRECONDITION_VIOLATION)?;
        let event = module
            .initialize(id, bytemuck::cast_slice(dependencies))?
            .ok_or(svc::INVALID_HANDLE)?;
        Ok(Self {
            id,
            module,
            event: KernelEvent::from_handles(Some(event), None, clear_mode),
        })
    }

    #[doc(alias = "GetId")]
    pub const fn id(&self) -> PmModuleId {
        self.id
    }

    /// Returns the event that signals when there is a [request](Self::request).
    #[doc(alias = "GetEventPointer")]
    pub const fn event(&self) -> &KernelEvent {
        &self.event
    }

    /// Returns the state to prepare for, and flags that have no known meaning.
    #[doc(alias = "GetRequest")]
    pub fn request(&self) -> Result<(PmState, u32)> {
        self.module.get_request()
    }

    /// Says that the module is ready for `state`.
    ///
    /// There is no way to refuse. A program that cannot prepare has to end.
    pub fn acknowledge(&self, state: PmState) -> Result {
        if target_firmware() >= TargetFirmware::V5_1_0 {
            self.module.acknowledge_ex(state)
        } else {
            self.module.acknowledge()
        }
    }

    /// Unregisters the module.
    pub fn finalize(self) -> Result {
        self.module.finalize()
    }
}
