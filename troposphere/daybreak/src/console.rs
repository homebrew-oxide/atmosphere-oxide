// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use ams_daybreak::{System, UpdateService};
use nx::app::Services;
use nx::fs::EntryKind;
use nx::services::hiddbg::Hiddbg;
use nx::services::ns::Ns;
use nx::services::spl::{ConfigItem, General};
use nx::services::spsm::PowerStateManager;
use nx::sf::result::LibnxError;
use nx::{Horizon, Result, ResultCode, env, fs};

/// The services behind the menus.
pub struct Console {
    pub services: Rc<Services>,
    pub power: PowerStateManager<Horizon>,
    pub secure_monitor: General<Horizon>,
    pub ns: Ns<Horizon>,
    pub hid_debug: Hiddbg<Horizon>,
}

/// The code of the service that failed.
pub fn file_error(error: fs::Error) -> ResultCode {
    error.result().unwrap_or(LibnxError::NotFound.code())
}

impl System for Console {
    type Kernel = Horizon;

    fn config(&self, item: u32) -> Result<u64> {
        self.secure_monitor.config(ConfigItem(item))
    }

    fn is_nso(&self) -> bool {
        env::is_nso()
    }

    fn update_service(&self) -> Result<UpdateService<Horizon>> {
        // SAFETY: no request to `ams:su` has an address in its data, and nothing hands out the
        // session.
        #[allow(unsafe_code)]
        let client = unsafe { self.services.sm.client("ams:su") }?;
        Ok(UpdateService::new(client))
    }

    fn folders(&self, path: &str) -> Result<Vec<String>> {
        let entries = fs::read_dir(path).map_err(file_error)?;
        Ok(entries
            .flatten()
            .filter(|entry| entry.kind == EntryKind::Directory)
            .map(|entry| entry.name)
            .collect())
    }

    fn is_ex_fat_supported(&self) -> bool {
        self.services.fs.is_ex_fat_supported().unwrap_or(false)
    }

    fn deactivate_home_button(&self) {
        // The installation also works with the button.
        let _ = self.hid_debug.deactivate_home_button();
    }

    fn reset_to_factory_settings_for_refurbishment(&self) -> Result<()> {
        self.ns
            .factory_reset()?
            .reset_to_factory_settings_for_refurbishment()
    }

    fn reset_to_factory_settings(&self) -> Result<()> {
        self.ns.factory_reset()?.reset_to_factory_settings()
    }

    fn shut_down(&self) {
        if let Some(applet) = &self.services.applet
            && let Ok(functions) = applet.application_functions()
        {
            // This only returns when it fails.
            let _ = functions.request_to_shutdown();
        }
        let _ = self.power.shutdown(false);
    }

    fn reboot(&self) {
        if let Some(applet) = &self.services.applet
            && let Ok(functions) = applet.application_functions()
        {
            // This only returns when it fails.
            let _ = functions.request_to_reboot();
        }
        let _ = self.power.shutdown(true);
    }
}
