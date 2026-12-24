// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::time::Duration;

use ams_os::expect_success;
use ams_settings::{FirmwareVersion, SettingsItemKey, SettingsName, SystemSettings};
use ams_util::TimeSpan;

const FATAL: SettingsName = SettingsName::new("fatal");
const TRANSITION: SettingsItemKey = SettingsItemKey::new("transition_to_fatal");
const QUEST_INTERVAL: SettingsItemKey = SettingsItemKey::new("quest_reboot_interval_second");

const ATMOSPHERE: SettingsName = SettingsName::new("atmosphere");
const AUTO_REBOOT_INTERVAL: SettingsItemKey = SettingsItemKey::new("fatal_auto_reboot_interval");

/// The settings that matter for a crash.
#[doc(alias = "FatalConfig")]
#[derive(Clone, Debug)]
pub struct Config {
    pub firmware_version: FirmwareVersion,
    /// Whether the console shows games in a shop.
    #[doc(alias = "IsQuest")]
    pub is_quest: bool,
    /// Whether the console stops and shows the crash.
    #[doc(alias = "ShouldTransitionToFatal")]
    pub shows_crashes: bool,
    /// How long a console in a shop shows the crash.
    #[doc(alias = "GetQuestRebootTimeoutInterval")]
    pub quest_reboot_interval: TimeSpan,
    /// How long other consoles show it, if they do not wait for the user.
    #[doc(alias = "GetFatalRebootTimeoutInterval")]
    #[doc(alias = "IsFatalRebootEnabled")]
    pub auto_reboot_interval: Option<TimeSpan>,
}

impl Config {
    /// # Panics
    ///
    /// Panics if the settings are not there.
    pub fn read(settings: &SystemSettings) -> Self {
        let shows_crashes: u8 = expect_success(settings.item(&FATAL, &TRANSITION));
        let quest_seconds: u64 = expect_success(settings.item(&FATAL, &QUEST_INTERVAL));

        let mut milliseconds = [0; 8];
        let size = settings.read_item(&ATMOSPHERE, &AUTO_REBOOT_INTERVAL, &mut milliseconds);
        let milliseconds = match expect_success(size) == milliseconds.len() {
            true => u64::from_le_bytes(milliseconds),
            false => 0,
        };

        Self {
            firmware_version: expect_success(settings.firmware_version()),
            is_quest: settings.is_quest().unwrap_or(false),
            shows_crashes: shows_crashes != 0,
            quest_reboot_interval: Duration::from_secs(quest_seconds).into(),
            auto_reboot_interval: (milliseconds != 0)
                .then(|| Duration::from_millis(milliseconds).into()),
        }
    }
}
