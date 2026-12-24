// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

use alloc::string::String;
use alloc::vec::Vec;

use nx_sf::{Kernel, ResultCode};

use crate::update::UpdateService;

/// What the menus need from the console.
pub trait System {
    type Kernel: Kernel;

    /// Asks the secure monitor for a configuration item.
    fn config(&self, item: u32) -> Result<u64, ResultCode>;

    /// Whether the program was started as an NSO and not by a homebrew loader.
    fn is_nso(&self) -> bool;

    /// Opens a session to `ams:su`.
    fn update_service(&self) -> Result<UpdateService<Self::Kernel>, ResultCode>;

    /// The names of the folders in a folder of the SD card, in any order.
    fn folders(&self, path: &str) -> Result<Vec<String>, ResultCode>;

    /// Whether the installed firmware can read exFAT.
    fn is_ex_fat_supported(&self) -> bool;

    fn deactivate_home_button(&self);

    /// Not available on every system version.
    fn reset_to_factory_settings_for_refurbishment(&self) -> Result<(), ResultCode>;

    fn reset_to_factory_settings(&self) -> Result<(), ResultCode>;

    fn shut_down(&self);

    fn reboot(&self);
}
