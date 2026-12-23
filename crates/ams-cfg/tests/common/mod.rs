// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ams_cfg::{SdCard, SdCardAccess};
use ams_fs::FileSystem;
use ams_fs_mock::MockFileSystem;
use ams_results::{Error, Result};
use ams_sm::ServiceName;

/// A console whose services start when the test says so.
#[derive(Clone, Debug, Default)]
pub struct Access {
    pub files: MockFileSystem,
    pub services: Arc<Mutex<Vec<ServiceName>>>,
    pub waits: Arc<Mutex<Vec<ServiceName>>>,
    pub opened: Arc<AtomicUsize>,
    pub failure: Option<Error>,
}

pub const SERVICES: [&str; 4] = ["pcv", "gpio", "pinmux", "psc:m"];

impl Access {
    pub fn ready() -> Self {
        let access = Self::default();
        *access.services.lock().unwrap() = SERVICES.map(ServiceName::new).to_vec();
        access
    }

    pub fn sd_card(&self) -> SdCard<Self> {
        SdCard::new(self.clone())
    }
}

impl SdCardAccess for Access {
    fn has_service(&self, name: ServiceName) -> Result<bool> {
        Ok(self.services.lock().unwrap().contains(&name))
    }

    fn wait_service(&self, name: ServiceName) -> Result {
        self.waits.lock().unwrap().push(name);
        Ok(())
    }

    fn open_sd_card(&self) -> Result<Arc<dyn FileSystem>> {
        self.opened.fetch_add(1, Ordering::Relaxed);
        match self.failure {
            Some(error) => Err(error),
            None => Ok(Arc::new(self.files.clone())),
        }
    }
}
