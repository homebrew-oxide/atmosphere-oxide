// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use core::fmt;

use ams_fs::{DirectoryEntryType, FileSystem, OpenMode, PathBuf, ReadOption};
use ams_ini::Entry;
use ams_ncm_types::ProgramId;
use ams_os::{Mutex, abort_with, expect_success};
use ams_results::Result;
use ams_sm::{MitmProcessInfo, ServiceName};

/// The driver of the SD card needs these services.
#[doc(alias = "RequiredServicesForSdCardAccess")]
pub const REQUIRED_SERVICES: [ServiceName; 4] = [
    ServiceName::new("pcv"),
    ServiceName::new("gpio"),
    ServiceName::new("pinmux"),
    ServiceName::new("psc:m"),
];

/// Opens the file system of the SD card.
pub trait SdCardAccess {
    /// See [`has_service`](ams_sm::ServiceManager::has_service).
    fn has_service(&self, name: ServiceName) -> Result<bool>;

    /// See [`wait_service`](ams_sm::ServiceManager::wait_service).
    fn wait_service(&self, name: ServiceName) -> Result;

    #[doc(alias = "fsOpenSdCardFileSystem")]
    fn open_sd_card(&self) -> Result<Arc<dyn FileSystem>>;
}

/// The SD card, which can be used some time after the start of the console.
///
/// An error while it opens aborts, because it comes too late for a program to go on without it.
pub struct SdCard<A> {
    access: A,
    file_system: Mutex<Option<Arc<dyn FileSystem>>>,
}

impl<A> fmt::Debug for SdCard<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SdCard").finish_non_exhaustive()
    }
}

impl<A: SdCardAccess> SdCard<A> {
    pub const fn new(access: A) -> Self {
        Self {
            access,
            file_system: Mutex::new(None),
        }
    }

    #[doc(alias = "IsSdCardRequiredServicesReady")]
    pub fn are_required_services_ready(&self) -> bool {
        REQUIRED_SERVICES
            .into_iter()
            .all(|name| self.access.has_service(name) == Ok(true))
    }

    #[doc(alias = "WaitSdCardRequiredServicesReady")]
    pub fn wait_required_services(&self) {
        for name in REQUIRED_SERVICES {
            expect_success(self.access.wait_service(name));
        }
    }

    /// Returns the file system, or nothing while the services are not ready. Never waits for them.
    pub fn file_system(&self) -> Option<Arc<dyn FileSystem>> {
        let mut file_system = self.file_system.lock();
        if file_system.is_none() && self.are_required_services_ready() {
            *file_system = Some(expect_success(self.access.open_sd_card()));
        }
        file_system.clone()
    }

    /// Returns whether the card can be used, and opens it if that is possible now.
    #[doc(alias = "IsSdCardInitialized")]
    pub fn is_initialized(&self) -> bool {
        self.file_system().is_some()
    }

    /// Waits until the card can be used, and returns its file system.
    #[doc(alias = "WaitSdCardInitialized")]
    pub fn wait_initialized(&self) -> Arc<dyn FileSystem> {
        let mut file_system = self.file_system.lock();
        let file_system = file_system.get_or_insert_with(|| {
            self.wait_required_services();
            expect_success(self.access.open_sd_card())
        });
        file_system.clone()
    }

    /// Returns whether there is a flag for the program, or one for all homebrew if it is homebrew.
    #[doc(alias = "HasFlag")]
    pub fn has_flag(&self, process: &MitmProcessInfo, flag: &str) -> bool {
        self.has_content_specific_flag(ProgramId(process.program_id), flag)
            || process.override_status.is_hbl() && self.has_hbl_flag(flag)
    }

    #[doc(alias = "HasContentSpecificFlag")]
    pub fn has_content_specific_flag(&self, program_id: ProgramId, flag: &str) -> bool {
        self.has_file(format_args!(
            "/atmosphere/contents/{program_id}/flags/{flag}.flag"
        ))
    }

    #[doc(alias = "HasGlobalFlag")]
    pub fn has_global_flag(&self, flag: &str) -> bool {
        self.has_file(format_args!("/atmosphere/flags/{flag}.flag"))
    }

    #[doc(alias = "HasHblFlag")]
    pub fn has_hbl_flag(&self, flag: &str) -> bool {
        self.has_file(format_args!("/atmosphere/flags/hbl_{flag}.flag"))
    }

    /// # Panics
    ///
    /// If the card cannot be used yet.
    #[doc(alias = "DeleteGlobalFlag")]
    pub fn delete_global_flag(&self, flag: &str) -> Result {
        let file_system = self.file_system().expect("the SD card is not ready");
        let path = PathBuf::fixed(format_args!("/atmosphere/flags/{flag}.flag"))?;
        file_system.delete_file(path.as_path())
    }

    #[doc(alias = "HasFlagFile")]
    fn has_file(&self, path: fmt::Arguments<'_>) -> bool {
        let Some(file_system) = self.file_system() else {
            return false;
        };
        let entry_type =
            PathBuf::fixed(path).and_then(|path| file_system.entry_type(path.as_path()));
        entry_type == Ok(DirectoryEntryType::FILE)
    }

    /// Parses a configuration file if it is there.
    #[doc(alias = "ParseIniFile")]
    pub(crate) fn parse_ini(
        &self,
        path: fmt::Arguments<'_>,
        handler: impl FnMut(Entry<'_>) -> bool,
    ) {
        let Some(file_system) = self.file_system() else {
            return;
        };
        let file = PathBuf::fixed(path)
            .and_then(|path| file_system.open_file(path.as_path(), OpenMode::READ));
        let Ok(file) = file else {
            return;
        };

        let mut offset = 0;
        let read = |buffer: &mut [u8]| {
            let count = file.read(offset, buffer, ReadOption::empty())?;
            offset += count as i64;
            Ok(count)
        };
        // Lines with errors do not count, and the rest of the file does.
        if let Err(ams_ini::Error::Read(error)) = ams_ini::parse_from(read, handler) {
            abort_with(error);
        }
    }
}
