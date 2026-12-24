// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::borrow::Borrow;

use ams_cfg::Console;
use ams_hid::Controllers;
use ams_ncm_types::{ProgramId, SystemProgramId};
use ams_results::Result;
use ams_sm::ServiceManager;

/// The buttons of the service `hid`, and the programs that the caller knows about.
///
/// The program that captures overrides is the loader, which has its own list of the programs that
/// it started. It must not ask `pm:info`, because the process manager waits for it at that time.
#[derive(Debug)]
pub struct RemoteConsole<S, F> {
    services: S,
    has_launched: F,
    controllers: Controllers,
}

impl<S, F> RemoteConsole<S, F>
where
    S: Borrow<ServiceManager>,
    F: Fn(ProgramId) -> bool,
{
    /// `has_launched` returns whether a program started since the console did. Does not connect to
    /// `hid` yet.
    pub const fn new(services: S, has_launched: F) -> Self {
        Self {
            services,
            has_launched,
            controllers: Controllers::new(),
        }
    }
}

impl<S, F> Console for RemoteConsole<S, F>
where
    S: Borrow<ServiceManager>,
    F: Fn(ProgramId) -> bool,
{
    fn has_launched_boot_program(&self, program_id: ProgramId) -> bool {
        (self.has_launched)(program_id)
    }

    fn keys_held(&self) -> Result<u64> {
        self.controllers.keys_held(self.services.borrow(), || {
            (self.has_launched)(SystemProgramId::HID.into())
        })
    }
}
