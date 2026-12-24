// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;

use ams_ncm::{ContentManager, ContentMetaDatabase, ContentStorage, Path};
use ams_ncm_types::{ContentId, DataId, ProgramId, StorageId};
use ams_os::Mutex;
use ams_results::{Result, lr, ncm};
use ams_sf::{InArray, InStruct, OutStruct};

use crate::interface::ILocationResolver;
use crate::registry::Registry;

struct Redirection {
    path: Path,
    /// These go away together when the system starts another application.
    #[doc(alias = "RedirectionFlags_Application")]
    is_for_application: bool,
}

/// What a path is for. Each kind has its own redirections.
#[derive(Clone, Copy)]
enum Kind {
    Program,
    DebugProgram,
    Control,
    HtmlDocument,
    LegalInformation,
}

const KINDS: usize = Kind::LegalInformation as usize + 1;

/// The contents of a storage.
struct Contents {
    database: Arc<dyn ContentMetaDatabase>,
    storage: Arc<dyn ContentStorage>,
}

impl Contents {
    fn open(manager: &dyn ContentManager, id: StorageId) -> Result<Self> {
        let database = manager.open_content_meta_database(id)?;
        let storage = manager.open_content_storage(id)?;
        Ok(Self { database, storage })
    }
}

struct State {
    redirections: [Registry<ProgramId, Redirection>; KINDS],
    /// `None` finds only redirections.
    contents: Option<Contents>,
    is_enabled: bool,
}

impl State {
    fn find(&self, kind: Kind, id: ProgramId) -> Option<Path> {
        let redirection = self.redirections[kind as usize].find(id)?;
        Some(redirection.path)
    }

    fn clear_redirections(&mut self) {
        for redirections in &mut self.redirections {
            redirections.clear();
        }
    }

    /// Returns `None` if the resolver is disabled or has no contents.
    fn installed_path(
        &self,
        find: impl FnOnce(&dyn ContentMetaDatabase) -> Result<ContentId>,
    ) -> Option<Result<Path>> {
        let contents = self.contents.as_ref().filter(|_| self.is_enabled)?;
        let content_id = find(&*contents.database);
        Some(content_id.and_then(|content_id| contents.storage.path(content_id)))
    }

    fn program_path(&self, id: ProgramId) -> Result<Path> {
        if let Some(path) = self.find(Kind::Program, id) {
            return Ok(path);
        }
        match self.installed_path(|database| database.latest_program(id)) {
            None | Some(Err(ncm::CONTENT_META_NOT_FOUND)) => Err(lr::PROGRAM_NOT_FOUND),
            Some(path) => path,
        }
    }

    fn program_path_for_debug(&self, id: ProgramId) -> Result<Path> {
        if let Some(path) = self.find(Kind::DebugProgram, id) {
            return Ok(path);
        }
        if !self.is_enabled {
            return Err(lr::DEBUG_PROGRAM_NOT_FOUND);
        }
        match self.program_path(id) {
            Err(lr::PROGRAM_NOT_FOUND) => Err(lr::DEBUG_PROGRAM_NOT_FOUND),
            path => path,
        }
    }
}

/// Finds the contents of one storage, or only redirections.
#[doc(alias("ContentLocationResolverImpl", "RedirectOnlyLocationResolverImpl"))]
pub struct LocationResolverService {
    source: Option<(Arc<dyn ContentManager>, StorageId)>,
    state: Mutex<State>,
}

impl LocationResolverService {
    /// Creates a resolver that only finds redirections, and that nobody can disable.
    pub fn new() -> Self {
        Self {
            source: None,
            state: Mutex::new(State {
                redirections: [const { Registry::new(usize::MAX) }; KINDS],
                contents: None,
                is_enabled: true,
            }),
        }
    }

    pub fn with_contents(
        manager: Arc<dyn ContentManager>,
        storage_id: StorageId,
        is_enabled: bool,
    ) -> Result<Self> {
        let contents = Contents::open(&*manager, storage_id)?;
        let resolver = Self {
            source: Some((manager, storage_id)),
            ..Self::new()
        };
        {
            let mut state = resolver.state.lock();
            state.contents = Some(contents);
            state.is_enabled = is_enabled;
        }
        Ok(resolver)
    }

    fn resolve(&self, mut path: OutStruct<'_, Path>, kind: Kind, id: ProgramId) -> Result {
        let state = self.state.lock();
        let found = match kind {
            Kind::Program => state.program_path(id)?,
            Kind::DebugProgram => state.program_path_for_debug(id)?,
            _ => state.find(kind, id).ok_or(match kind {
                Kind::Control => lr::CONTROL_NOT_FOUND,
                Kind::HtmlDocument => lr::HTML_DOCUMENT_NOT_FOUND,
                _ => lr::LEGAL_INFORMATION_NOT_FOUND,
            })?,
        };
        path.write(&found);
        Ok(())
    }

    fn redirect(&self, kind: Kind, path: InStruct<'_, Path>, id: ProgramId) -> Result {
        let redirection = Redirection {
            path: path.read(),
            is_for_application: false,
        };
        let mut state = self.state.lock();
        state.redirections[kind as usize].insert(id, ProgramId::INVALID, redirection)
    }

    fn redirect_for_application(
        &self,
        kind: Kind,
        path: InStruct<'_, Path>,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        let redirection = Redirection {
            path: path.read(),
            is_for_application: true,
        };
        let mut state = self.state.lock();
        state.redirections[kind as usize].insert(id, owner_id, redirection)
    }

    fn erase(&self, kind: Kind, id: ProgramId) -> Result {
        self.state.lock().redirections[kind as usize].remove(id);
        Ok(())
    }
}

impl ILocationResolver for LocationResolverService {
    fn resolve_program_path(&self, path: OutStruct<'_, Path>, id: ProgramId) -> Result {
        self.resolve(path, Kind::Program, id)
    }

    fn redirect_program_path(&self, path: InStruct<'_, Path>, id: ProgramId) -> Result {
        self.redirect(Kind::Program, path, id)
    }

    fn resolve_application_control_path(&self, path: OutStruct<'_, Path>, id: ProgramId) -> Result {
        self.resolve(path, Kind::Control, id)
    }

    fn resolve_application_html_document_path(
        &self,
        path: OutStruct<'_, Path>,
        id: ProgramId,
    ) -> Result {
        self.resolve(path, Kind::HtmlDocument, id)
    }

    fn resolve_data_path(&self, mut path: OutStruct<'_, Path>, id: DataId) -> Result {
        let state = self.state.lock();
        let found = state.installed_path(|database| database.latest_data(id));
        path.write(&found.ok_or(lr::DATA_NOT_FOUND)??);
        Ok(())
    }

    fn redirect_application_control_path_deprecated(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
    ) -> Result {
        self.redirect_for_application(Kind::Control, path, id, ProgramId::INVALID)
    }

    fn redirect_application_control_path(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        self.redirect_for_application(Kind::Control, path, id, owner_id)
    }

    fn redirect_application_html_document_path_deprecated(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
    ) -> Result {
        self.redirect_for_application(Kind::HtmlDocument, path, id, ProgramId::INVALID)
    }

    fn redirect_application_html_document_path(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        self.redirect_for_application(Kind::HtmlDocument, path, id, owner_id)
    }

    fn resolve_application_legal_information_path(
        &self,
        path: OutStruct<'_, Path>,
        id: ProgramId,
    ) -> Result {
        self.resolve(path, Kind::LegalInformation, id)
    }

    fn redirect_application_legal_information_path_deprecated(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
    ) -> Result {
        self.redirect_for_application(Kind::LegalInformation, path, id, ProgramId::INVALID)
    }

    fn redirect_application_legal_information_path(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        self.redirect_for_application(Kind::LegalInformation, path, id, owner_id)
    }

    /// Opens the contents again, and forgets all redirections.
    fn refresh(&self) -> Result {
        let contents = match &self.source {
            Some((manager, storage_id)) => Some(Contents::open(&**manager, *storage_id)?),
            None => None,
        };
        let mut state = self.state.lock();
        state.contents = contents;
        state.clear_redirections();
        Ok(())
    }

    fn redirect_application_program_path_deprecated(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
    ) -> Result {
        self.redirect_for_application(Kind::Program, path, id, ProgramId::INVALID)
    }

    fn redirect_application_program_path(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        self.redirect_for_application(Kind::Program, path, id, owner_id)
    }

    fn clear_application_redirection_deprecated(&self) -> Result {
        for redirections in &mut self.state.lock().redirections {
            redirections.retain(|redirection| !redirection.is_for_application);
        }
        Ok(())
    }

    fn clear_application_redirection(&self, excluding_ids: InArray<'_, ProgramId>) -> Result {
        for redirections in &mut self.state.lock().redirections {
            redirections.retain_owners(|owner_id| excluding_ids.iter().any(|id| id == owner_id));
        }
        Ok(())
    }

    fn erase_program_redirection(&self, id: ProgramId) -> Result {
        self.erase(Kind::Program, id)
    }

    fn erase_application_control_redirection(&self, id: ProgramId) -> Result {
        self.erase(Kind::Control, id)
    }

    fn erase_application_html_document_redirection(&self, id: ProgramId) -> Result {
        self.erase(Kind::HtmlDocument, id)
    }

    fn erase_application_legal_information_redirection(&self, id: ProgramId) -> Result {
        self.erase(Kind::LegalInformation, id)
    }

    fn resolve_program_path_for_debug(&self, path: OutStruct<'_, Path>, id: ProgramId) -> Result {
        self.resolve(path, Kind::DebugProgram, id)
    }

    fn redirect_program_path_for_debug(&self, path: InStruct<'_, Path>, id: ProgramId) -> Result {
        self.redirect(Kind::DebugProgram, path, id)
    }

    fn redirect_application_program_path_for_debug_deprecated(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
    ) -> Result {
        self.redirect_for_application(Kind::DebugProgram, path, id, ProgramId::INVALID)
    }

    fn redirect_application_program_path_for_debug(
        &self,
        path: InStruct<'_, Path>,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        self.redirect_for_application(Kind::DebugProgram, path, id, owner_id)
    }

    fn erase_program_redirection_for_debug(&self, id: ProgramId) -> Result {
        self.erase(Kind::DebugProgram, id)
    }

    fn disable(&self) -> Result {
        if self.source.is_some() {
            self.state.lock().is_enabled = false;
        }
        Ok(())
    }
}
