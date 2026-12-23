// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::borrow::Cow;

use ams_ncm_types::{ProgramId, SystemAppletId};
use ams_os::Mutex;
use ams_results::Result;
use ams_settings::{LanguageCode, RegionCode};
use ams_sm::{OverrideFlags, OverrideStatus};

use crate::override_config::{ContentConfig, OverrideConfig};
use crate::{SdCard, SdCardAccess};

/// What the overrides depend on besides the files.
pub trait Console {
    #[doc(alias = "pm::info::HasLaunchedBootProgram")]
    fn has_launched_boot_program(&self, program_id: ProgramId) -> bool;

    /// Returns the buttons that are down on any controller, with the bits of `HidNpadButton`.
    #[doc(alias = "hid::GetKeysHeld")]
    fn keys_held(&self) -> Result<u64>;
}

/// The language and the region that a program gets instead of those in the settings.
///
/// The language comes from the user, so check it with [`LanguageCode::is_valid`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OverrideLocale {
    pub language_code: Option<LanguageCode>,
    pub region_code: Option<RegionCode>,
}

/// What the user wants to replace in programs.
///
/// Every program that starts reads `override_config.ini` again. An entry that is gone from the file
/// keeps its value until the console starts again.
#[derive(Debug)]
pub struct Overrides {
    config: Mutex<OverrideConfig>,
}

impl Default for Overrides {
    fn default() -> Self {
        Self::new()
    }
}

impl Overrides {
    pub const fn new() -> Self {
        Self {
            config: Mutex::new(OverrideConfig::new()),
        }
    }

    /// Decides what to replace in a program that starts now.
    ///
    /// System modules, and all programs before the home menu, can always have replacements on the SD
    /// card, but never through the homebrew loader. Without the card nothing is replaced.
    #[doc(alias = "CaptureOverrideStatus")]
    pub fn capture<A: SdCardAccess>(
        &self,
        sd_card: &SdCard<A>,
        console: &impl Console,
        program_id: ProgramId,
    ) -> OverrideStatus {
        let mut status = OverrideStatus::default();
        if !sd_card.is_initialized() {
            return status;
        }
        if program_id < SystemAppletId::START.into()
            || !console.has_launched_boot_program(SystemAppletId::QLAUNCH.into())
        {
            status.flags |= OverrideFlags::PROGRAM_SPECIFIC;
            return status;
        }

        let mut config = self.config.lock();
        sd_card.parse_ini(
            format_args!("/atmosphere/config/override_config.ini"),
            |entry| config.set(entry),
        );
        let Ok(keys_held) = console.keys_held() else {
            return status;
        };
        status.keys_held = keys_held;
        config.apply_hbl(&mut status, program_id);

        let content = content_config(&config, sd_card, program_id);
        if content.key.matches(keys_held) {
            status.flags |= OverrideFlags::PROGRAM_SPECIFIC;
        }
        if !status.is_hbl() && content.cheat_key.matches(keys_held) {
            status.flags |= OverrideFlags::CHEAT_ENABLED;
        }
        status
    }

    #[doc(alias = "GetOverrideLocale")]
    pub fn locale<A: SdCardAccess>(
        &self,
        sd_card: &SdCard<A>,
        program_id: ProgramId,
    ) -> OverrideLocale {
        content_config(&self.config.lock(), sd_card, program_id).locale
    }

    /// Returns the path of the homebrew loader on the SD card. It starts with a slash, but comes from
    /// the user and does not have to be normalized.
    #[doc(alias = "GetHblPath")]
    pub fn hbl_path(&self) -> Cow<'static, [u8]> {
        self.config.lock().hbl_path.clone()
    }
}

#[doc(alias = "GetContentOverrideConfig")]
fn content_config<A: SdCardAccess>(
    config: &OverrideConfig,
    sd_card: &SdCard<A>,
    program_id: ProgramId,
) -> ContentConfig {
    let mut content = config.content_defaults();
    sd_card.parse_ini(
        format_args!("/atmosphere/contents/{program_id}/config.ini"),
        |entry| content.set(entry),
    );
    content
}
