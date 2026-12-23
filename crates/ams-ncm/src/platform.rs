// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;

use ams_fs::{ContentAttributes, FileSystem};
use ams_ncm_types::ProgramId;
use ams_results::Result;

use crate::{Path, RightsId};

/// What contents need from other services.
pub trait Platform: Send + Sync {
    /// Returns the ticket that the content at a path needs.
    fn rights_id(&self, path: &Path, attributes: ContentAttributes) -> Result<RightsId>;

    /// Returns the program that the content at a path belongs to.
    fn program_id(&self, path: &Path, attributes: ContentAttributes) -> Result<ProgramId>;

    /// Opens the files in the content of type [`META`](ams_ncm_types::ContentType::META) at a path.
    fn open_content_meta(
        &self,
        path: &Path,
        attributes: ContentAttributes,
    ) -> Result<Arc<dyn FileSystem>>;

    /// Returns whether this is a console for developers.
    fn is_development(&self) -> bool;
}
