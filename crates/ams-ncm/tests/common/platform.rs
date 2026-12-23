// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ams_fs::{ContentAttributes, FileSystem};
use ams_ncm::{Path, Platform, RightsId};
use ams_ncm_types::ProgramId;
use ams_results::{Error, Result, fs};

/// The other services as far as contents need them.
#[derive(Default)]
pub struct TestPlatform {
    /// The files in content metas by path.
    pub metas: Mutex<BTreeMap<String, Arc<dyn FileSystem>>>,
    /// The error of contents that are not in `metas`.
    pub meta_error: Option<Error>,
    /// The paths of all requests for tickets.
    pub rights_id_requests: Mutex<Vec<String>>,
}

pub fn text(path: &Path) -> String {
    String::from_utf8(path.as_bytes().to_vec()).unwrap()
}

/// The ticket of the content at a path is the same for all paths with this length.
pub fn rights_id_of(path: &str) -> RightsId {
    RightsId::new(ams_fs::RightsId([path.len() as u8; 16]), 7)
}

impl Platform for TestPlatform {
    fn rights_id(&self, path: &Path, _attributes: ContentAttributes) -> Result<RightsId> {
        let path = text(path);
        let rights_id = rights_id_of(&path);
        if path.contains("directory") {
            return Err(fs::TARGET_NOT_FOUND);
        }
        self.rights_id_requests.lock().unwrap().push(path);
        Ok(rights_id)
    }

    fn program_id(&self, path: &Path, _attributes: ContentAttributes) -> Result<ProgramId> {
        Ok(ProgramId(path.as_bytes().len() as u64))
    }

    fn open_content_meta(
        &self,
        path: &Path,
        _attributes: ContentAttributes,
    ) -> Result<Arc<dyn FileSystem>> {
        let metas = self.metas.lock().unwrap();
        let file_system = metas.get(&text(path)).cloned();
        file_system.ok_or(self.meta_error.unwrap_or(fs::TARGET_NOT_FOUND))
    }

    fn is_development(&self) -> bool {
        true
    }
}
