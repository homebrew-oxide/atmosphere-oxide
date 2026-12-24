// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::convert::Infallible;

use ams_htclow::Manager;
use ams_os::ClearMode;
use ams_psc::{PmModule, PmModuleId, PmState};
use ams_sf::Result;
use ams_sm::ServiceManager;

/// Brings the connection to the computer into the state of the console.
#[derive(Debug)]
pub struct PowerStates {
    manager: &'static Manager,
    is_asleep: bool,
    is_suspended: bool,
}

impl PowerStates {
    pub const fn new(manager: &'static Manager) -> Self {
        Self {
            manager,
            is_asleep: false,
            is_suspended: false,
        }
    }

    /// Prepares for a new state. Others than these change nothing.
    pub fn change(&mut self, state: PmState) {
        let (is_asleep, is_suspended) = match state {
            PmState::FULL_AWAKE => (false, false),
            PmState::MINIMUM_AWAKE => (true, false),
            PmState::SLEEP_READY
            | PmState::ESSENTIAL_SERVICES_SLEEP_READY
            | PmState::ESSENTIAL_SERVICES_AWAKE => (true, true),
            _ => return,
        };
        if is_asleep != self.is_asleep {
            self.manager.notify_power_state(!is_asleep);
            self.is_asleep = is_asleep;
        }
        if is_suspended != self.is_suspended {
            match is_suspended {
                true => self.manager.suspend(),
                false => self.manager.resume(),
            }
            self.is_suspended = is_suspended;
        }
    }
}

/// Handles the changes of the power state. This only returns if there is an error.
#[doc(alias = "InitializePowerStateMonitor")]
#[doc(alias = "LoopMonitorPowerState")]
pub fn monitor_power_state(
    services: &ServiceManager,
    manager: &'static Manager,
) -> Result<Infallible> {
    let dependencies = [PmModuleId::PCIE, PmModuleId::USB];
    let id = PmModuleId::TMA_HOST_IO;
    let module = PmModule::open(services, id, &dependencies, ClearMode::Auto)?;
    let mut states = PowerStates::new(manager);
    loop {
        module.event().wait();
        let (state, _) = module.request()?;
        states.change(state);
        module.acknowledge(state)?;
    }
}
