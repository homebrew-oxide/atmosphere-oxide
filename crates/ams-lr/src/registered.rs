// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm::Path;
use ams_ncm_types::ProgramId;
use ams_os::{Mutex, target_firmware};
use ams_results::{Result, lr};
use ams_sf::{InArray, InStruct, OutStruct, TargetFirmware};

use crate::interface::IRegisteredLocationResolver;
use crate::registry::Registry;

/// The paths of one kind of content.
struct Paths {
    redirections: Registry<ProgramId, Path>,
    registered: Registry<ProgramId, Path>,
}

impl Paths {
    fn new() -> Self {
        let capacity = match target_firmware() >= TargetFirmware::V9_0_0 {
            true => 0x20,
            false => 0x10,
        };
        Self {
            redirections: Registry::new(usize::MAX),
            registered: Registry::new(capacity),
        }
    }

    fn find(&self, id: ProgramId) -> Option<&Path> {
        let redirection = self.redirections.find(id);
        redirection.or_else(|| self.registered.find(id))
    }

    /// Forgets all others if there is no room.
    fn register(&mut self, id: ProgramId, owner_id: ProgramId, path: Path) -> Result {
        match self.registered.insert(id, owner_id, path) {
            Err(lr::TOO_MANY_REGISTERED_PATHS) => {
                self.registered.clear();
                self.registered.insert(id, owner_id, path)
            }
            result => result,
        }
    }

    /// Without programs to keep, this only forgets the redirections.
    fn refresh(&mut self, excluding_ids: &InArray<'_, ProgramId>) {
        let is_kept = |owner_id| excluding_ids.iter().any(|id| id == owner_id);
        if !excluding_ids.is_empty() {
            self.registered.retain_owners(is_kept);
        }
        self.redirections.retain_owners(is_kept);
    }
}

struct State {
    programs: Paths,
    html_documents: Paths,
}

/// Finds programs that other programs registered.
#[doc(alias = "RegisteredLocationResolverImpl")]
pub struct RegisteredLocationResolverService(Mutex<State>);

impl RegisteredLocationResolverService {
    pub fn new() -> Self {
        Self(Mutex::new(State {
            programs: Paths::new(),
            html_documents: Paths::new(),
        }))
    }
}

impl IRegisteredLocationResolver for RegisteredLocationResolverService {
    fn resolve_program_path(&self, mut path: OutStruct<'_, Path>, id: ProgramId) -> Result {
        let state = self.0.lock();
        path.write(state.programs.find(id).ok_or(lr::PROGRAM_NOT_FOUND)?);
        Ok(())
    }

    fn register_program_path_deprecated(&self, path: InStruct<'_, Path>, id: ProgramId) -> Result {
        self.register_program_path(path, id, ProgramId::INVALID)
    }

    fn register_program_path(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        self.0.lock().programs.register(id, owner_id, path.read())
    }

    fn unregister_program_path(&self, id: ProgramId) -> Result {
        self.0.lock().programs.registered.remove(id);
        Ok(())
    }

    fn redirect_program_path_deprecated(&self, path: InStruct<'_, Path>, id: ProgramId) -> Result {
        self.redirect_program_path(path, id, ProgramId::INVALID)
    }

    fn redirect_program_path(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        let mut state = self.0.lock();
        state
            .programs
            .redirections
            .insert(id, owner_id, path.read())
    }

    fn resolve_html_document_path(&self, mut path: OutStruct<'_, Path>, id: ProgramId) -> Result {
        let state = self.0.lock();
        let found = state.html_documents.find(id);
        path.write(found.ok_or(lr::HTML_DOCUMENT_NOT_FOUND)?);
        Ok(())
    }

    fn register_html_document_path_deprecated(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
    ) -> Result {
        self.register_html_document_path(path, id, ProgramId::INVALID)
    }

    fn register_html_document_path(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        let mut state = self.0.lock();
        state.html_documents.register(id, owner_id, path.read())
    }

    fn unregister_html_document_path(&self, id: ProgramId) -> Result {
        self.0.lock().html_documents.registered.remove(id);
        Ok(())
    }

    fn redirect_html_document_path_deprecated(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
    ) -> Result {
        self.redirect_html_document_path(path, id, ProgramId::INVALID)
    }

    fn redirect_html_document_path(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        let mut state = self.0.lock();
        state
            .html_documents
            .redirections
            .insert(id, owner_id, path.read())
    }

    fn refresh(&self) -> Result {
        let mut state = self.0.lock();
        state.programs.redirections.clear();
        state.html_documents.redirections.clear();
        Ok(())
    }

    fn refresh_excluding(&self, ids: InArray<'_, ProgramId>) -> Result {
        let mut state = self.0.lock();
        state.programs.refresh(&ids);
        state.html_documents.refresh(&ids);
        Ok(())
    }
}
