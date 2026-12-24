// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use core::borrow::Borrow;

use ams_cfg::SdCardAccess;
use ams_fs::{FileSystem, try_arc};
use ams_fs_client::{RemoteFileSystem, file_system_proxy};
use ams_results::{Result, fs, svc};
use ams_sm::{ServiceManager, ServiceName};

/// The SD card of the service `fsp-srv`.
///
/// `S` is a [`ServiceManager`] or a reference to one. While [`SdCard::wait_initialized`] waits,
/// nobody else can use that session.
///
/// [`SdCard::wait_initialized`]: ams_cfg::SdCard::wait_initialized
#[derive(Clone, Copy, Debug)]
pub struct RemoteSdCard<S>(S);

impl<S: Borrow<ServiceManager>> RemoteSdCard<S> {
    /// Does not connect to `fsp-srv` yet.
    pub const fn new(services: S) -> Self {
        Self(services)
    }
}

impl<S: Borrow<ServiceManager>> SdCardAccess for RemoteSdCard<S> {
    fn has_service(&self, name: ServiceName) -> Result<bool> {
        self.0.borrow().has_service(name)
    }

    fn wait_service(&self, name: ServiceName) -> Result {
        self.0.borrow().wait_service(name)
    }

    fn open_sd_card(&self) -> Result<Arc<dyn FileSystem>> {
        let file_system = file_system_proxy().open_sd_card_file_system()?;
        let file_system = RemoteFileSystem::from(file_system.ok_or(svc::INVALID_HANDLE)?);
        Ok(try_arc(
            file_system,
            fs::ALLOCATION_MEMORY_FAILED_IN_SD_CARD_A,
        )?)
    }
}
