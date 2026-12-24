// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the server needs from the rest of the system.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use ams_fs::{EventNotifier, FileSystem};
use ams_fs_client::{RemoteFileSystem, file_system_proxy, is_sd_card_inserted};
use ams_os::Mutex;
use ams_results::{Result, svc};
use ams_settings::{SettingsItemKey, SettingsName, SystemSettings};
use ams_sm::ServiceManager;
use ams_time::{Clocks, PosixTime, ServiceType, SystemClock};

/// What the server needs from the rest of the system.
pub trait Platform: Send + Sync {
    /// Returns the time that the user has set. It is zero or less as long as nobody has set it.
    #[doc(alias = "StandardUserSystemClock")]
    fn user_time(&self) -> Result<PosixTime>;

    /// Opens an event for SD cards that come and go.
    #[doc(alias = "OpenSdCardDetectionEventNotifier")]
    fn sd_card_notifier(&self) -> Result<Box<dyn EventNotifier>>;
    fn is_sd_card_inserted(&self) -> bool;
    #[doc(alias = "MountSdCard")]
    fn open_sd_card(&self) -> Result<Box<dyn FileSystem>>;
}

/// The services of the console.
#[derive(Debug, Default)]
pub struct Console {
    /// The server starts before the service for the time does.
    clocks: Mutex<Option<Clocks>>,
}

impl Console {
    pub const fn new() -> Self {
        Self {
            clocks: Mutex::new(None),
        }
    }
}

impl Platform for Console {
    fn user_time(&self) -> Result<PosixTime> {
        let mut clocks = self.clocks.lock();
        let clocks = match &mut *clocks {
            Some(clocks) => clocks,
            none => none.insert(Clocks::open(&ServiceManager::open()?, ServiceType::System)?),
        };
        clocks.current_time(SystemClock::User)
    }

    fn sd_card_notifier(&self) -> Result<Box<dyn EventNotifier>> {
        Ok(Box::new(
            ams_fs_client::open_sd_card_detection_event_notifier()?,
        ))
    }

    fn is_sd_card_inserted(&self) -> bool {
        is_sd_card_inserted()
    }

    fn open_sd_card(&self) -> Result<Box<dyn FileSystem>> {
        let file_system = file_system_proxy().open_sd_card_file_system()?;
        Ok(Box::new(RemoteFileSystem::from(
            file_system.ok_or(svc::INVALID_HANDLE)?,
        )))
    }
}

/// How the server works.
#[derive(Clone, Debug, Default)]
pub struct Config {
    /// Whether the logs go to the SD card.
    pub is_sd_card_enabled: bool,
    /// The directory for logs on the SD card, without a slash at its start.
    pub sd_card_directory: Vec<u8>,
    /// The serial number of the console, for the names of files.
    pub serial_number: String,
    /// Whether programs on a computer can connect to the server. If they can,
    /// [`LogManager::serve_host`](crate::LogManager::serve_host) needs a thread.
    #[doc(alias = "IsHtcEnabled")]
    pub is_host_enabled: bool,
}

impl Config {
    /// Reads the settings of the console.
    #[doc(alias("GetSdCardLoggingEnabled", "GetSdCardLogOutputDirectory"))]
    pub fn read(settings: &SystemSettings) -> Result<Self> {
        const LM: SettingsName = SettingsName::new("lm");
        const ATMOSPHERE: SettingsName = SettingsName::new("atmosphere");
        const IS_ENABLED: SettingsItemKey = SettingsItemKey::new("enable_sd_card_logging");
        const DIRECTORY: SettingsItemKey = SettingsItemKey::new("sd_card_log_output_directory");
        const IS_HOST_ENABLED: SettingsItemKey = SettingsItemKey::new("enable_htc");

        let mut sd_card_directory = vec![0; settings.item_size(&LM, &DIRECTORY)?];
        settings.read_item(&LM, &DIRECTORY, &mut sd_card_directory)?;
        if let Some(size) = sd_card_directory.iter().position(|&byte| byte == 0) {
            sd_card_directory.truncate(size);
        }
        let serial_number = settings.serial_number()?;
        Ok(Self {
            is_sd_card_enabled: settings.item::<u8>(&LM, &IS_ENABLED)? != 0,
            sd_card_directory,
            serial_number: String::from_utf8_lossy(serial_number.as_bytes()).into_owned(),
            is_host_enabled: settings.item::<u8>(&ATMOSPHERE, &IS_HOST_ENABLED)? != 0,
        })
    }
}
