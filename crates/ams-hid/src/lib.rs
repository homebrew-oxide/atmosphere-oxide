// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The buttons that are down on any controller.

#![no_std]
#![deny(unsafe_code)]

#[cfg(test)]
extern crate std;

mod interface;
#[allow(unsafe_code)]
mod shared_memory;
#[cfg(test)]
mod tests;

use ams_common::TargetFirmware;
use ams_os::{Mutex, expect_success, target_firmware};
use ams_results::{Error, Module, Result, sf};
use ams_sf::{AppletResourceUserId, SendProcessId, Session};
use ams_sm::{ServiceManager, ServiceName};

use crate::interface::{AppletResourceClient, HidServerClient};
use crate::shared_memory::ControllerMemory;

/// `hid` does not run yet.
#[doc(alias = "LibnxError_InitFail_HID")]
pub const NOT_RUNNING: Error = Module::new(345).error(32);

/// The `HidNpadIdType` of the players and of the console itself, in the order of the shared memory.
const NPAD_IDS: [u32; 9] = [0, 1, 2, 3, 4, 5, 6, 7, 0x20];

/// `HidNpadStyleSet_NpadStandard` and `HidNpadStyleTag_NpadSystemExt`
const STYLES: u32 = 0x1F | 1 << 29;

#[doc(alias = "HidNpadAttribute_IsConnected")]
const IS_CONNECTED: u32 = 1;

const NO_APPLET: AppletResourceUserId = AppletResourceUserId(0);

/// The sessions stay open for the memory.
#[derive(Debug)]
struct Hid {
    memory: ControllerMemory,
    _applet_resource: AppletResourceClient<Session>,
    _server: HidServerClient<Session>,
}

impl Hid {
    #[doc(alias = "InitializeHid")]
    fn open(session: Session) -> Result<Self> {
        let server = HidServerClient::from(session);
        let applet_resource = server
            .create_applet_resource(SendProcessId, NO_APPLET)?
            .ok_or(sf::PRECONDITION_VIOLATION)?;
        let handle = applet_resource.get_shared_memory_handle()?;
        let memory = ControllerMemory::map(handle.ok_or(sf::PRECONDITION_VIOLATION)?)?;

        let revision = match target_firmware() {
            version if version >= TargetFirmware::V18_0_0 => Some(5),
            version if version >= TargetFirmware::V8_0_0 => Some(3),
            version if version >= TargetFirmware::V6_0_0 => Some(2),
            version if version >= TargetFirmware::V5_0_0 => Some(1),
            _ => None,
        };
        match revision {
            Some(revision) => {
                server.activate_npad_with_revision(SendProcessId, revision, NO_APPLET)?;
            }
            None => server.activate_npad(SendProcessId, NO_APPLET)?,
        }
        server.set_supported_npad_id_type(SendProcessId, NO_APPLET, &NPAD_IDS)?;
        server.set_supported_npad_style_set(SendProcessId, STYLES, NO_APPLET)?;
        Ok(Self {
            memory,
            _applet_resource: applet_resource,
            _server: server,
        })
    }
}

/// All controllers. The first request opens `hid`.
#[derive(Debug)]
pub struct Controllers {
    hid: Mutex<Option<Hid>>,
}

impl Default for Controllers {
    fn default() -> Self {
        Self::new()
    }
}

impl Controllers {
    pub const fn new() -> Self {
        Self {
            hid: Mutex::new(None),
        }
    }

    /// Returns the buttons that are down on any connected controller, with the bits of
    /// `HidNpadButton`.
    ///
    /// Until `hid` is open, every call asks whether it was launched, and fails with [`NOT_RUNNING`]
    /// if it was not.
    ///
    /// # Panics
    ///
    /// Panics if `hid` was launched but does not work.
    #[doc(alias = "GetKeysHeld")]
    pub fn keys_held(
        &self,
        services: &ServiceManager,
        has_launched_hid: impl FnOnce() -> bool,
    ) -> Result<u64> {
        self.keys_held_with(|| {
            has_launched_hid().then(|| {
                let session = services.get_service(ServiceName::new("hid"));
                expect_success(session.and_then(Session::new))
            })
        })
    }

    fn keys_held_with(&self, open: impl FnOnce() -> Option<Session>) -> Result<u64> {
        let mut hid = self.hid.lock();
        let hid = match &mut *hid {
            Some(hid) => hid,
            hid => {
                let session = open().ok_or(NOT_RUNNING)?;
                hid.insert(expect_success(Hid::open(session)))
            }
        };
        let states = (0..NPAD_IDS.len()).filter_map(|npad| hid.memory.latest_state(npad));
        Ok(states
            .filter(|state| state.attributes & IS_CONNECTED != 0)
            .fold(0, |buttons, state| buttons | state.buttons))
    }
}
