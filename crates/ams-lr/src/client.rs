// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::{ApplicationId, DataId, ProgramId, StorageId};
use ams_os::target_firmware;
use ams_results::{Result, svc};
use ams_sf::{Session, TargetFirmware};
use ams_sm::{ServiceManager, ServiceName};

use crate::Path;
use crate::interface::{
    AddOnContentLocationResolverClient, LocationResolverClient, LocationResolverManagerClient,
    RegisteredLocationResolverClient,
};

/// Returns whether paths and contents have an owner.
fn has_owners() -> bool {
    target_firmware() >= TargetFirmware::V9_0_0
}

/// A session with the service `lr`.
#[doc(alias = "RemoteLocationResolverManagerImpl")]
#[derive(Debug)]
pub struct LocationResolverManager(LocationResolverManagerClient<Session>);

impl From<Session> for LocationResolverManager {
    fn from(session: Session) -> Self {
        Self(session.into())
    }
}

impl LocationResolverManager {
    #[doc(alias = "Initialize")]
    pub fn new(services: &ServiceManager) -> Result<Self> {
        let handle = services.get_service(ServiceName::new("lr"))?;
        Ok(Session::new(handle)?.into())
    }

    pub fn open_location_resolver(&self, storage_id: StorageId) -> Result<LocationResolver> {
        let client = self.0.open_location_resolver(storage_id)?;
        client.map(LocationResolver).ok_or(svc::INVALID_HANDLE)
    }

    pub fn open_registered_location_resolver(&self) -> Result<RegisteredLocationResolver> {
        let client = self.0.open_registered_location_resolver()?;
        client
            .map(RegisteredLocationResolver)
            .ok_or(svc::INVALID_HANDLE)
    }

    pub fn open_add_on_content_location_resolver(&self) -> Result<AddOnContentLocationResolver> {
        let client = self.0.open_add_on_content_location_resolver()?;
        client
            .map(AddOnContentLocationResolver)
            .ok_or(svc::INVALID_HANDLE)
    }

    pub fn refresh_location_resolver(&self, storage_id: StorageId) -> Result {
        self.0.refresh_location_resolver(storage_id)
    }

    /// Disables the resolvers of all other storages. The service has this since 15.0.0.
    pub fn set_enabled(&self, storage_ids: &[StorageId]) -> Result {
        self.0.set_enabled(storage_ids)
    }
}

/// Finds the contents of one storage. A redirection has priority over what is installed.
///
/// Redirections have an owner since 9.0.0. Older services ignore it.
#[doc(alias = "RemoteLocationResolverImpl")]
#[derive(Debug)]
pub struct LocationResolver(LocationResolverClient<Session>);

impl From<Session> for LocationResolver {
    fn from(session: Session) -> Self {
        Self(session.into())
    }
}

impl LocationResolver {
    pub fn resolve_program_path(&self, id: ProgramId) -> Result<Path> {
        let mut path = Path::EMPTY;
        self.0.resolve_program_path(&mut path, id)?;
        Ok(path)
    }

    pub fn redirect_program_path(&self, path: &Path, id: ProgramId) -> Result {
        self.0.redirect_program_path(path, id)
    }

    pub fn resolve_application_control_path(&self, id: ProgramId) -> Result<Path> {
        let mut path = Path::EMPTY;
        self.0.resolve_application_control_path(&mut path, id)?;
        Ok(path)
    }

    pub fn resolve_application_html_document_path(&self, id: ProgramId) -> Result<Path> {
        let mut path = Path::EMPTY;
        self.0
            .resolve_application_html_document_path(&mut path, id)?;
        Ok(path)
    }

    pub fn resolve_data_path(&self, id: DataId) -> Result<Path> {
        let mut path = Path::EMPTY;
        self.0.resolve_data_path(&mut path, id)?;
        Ok(path)
    }

    pub fn redirect_application_control_path(
        &self,
        path: &Path,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        if has_owners() {
            self.0.redirect_application_control_path(path, id, owner_id)
        } else {
            self.0
                .redirect_application_control_path_deprecated(path, id)
        }
    }

    pub fn redirect_application_html_document_path(
        &self,
        path: &Path,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        if has_owners() {
            self.0
                .redirect_application_html_document_path(path, id, owner_id)
        } else {
            self.0
                .redirect_application_html_document_path_deprecated(path, id)
        }
    }

    pub fn resolve_application_legal_information_path(&self, id: ProgramId) -> Result<Path> {
        let mut path = Path::EMPTY;
        self.0
            .resolve_application_legal_information_path(&mut path, id)?;
        Ok(path)
    }

    pub fn redirect_application_legal_information_path(
        &self,
        path: &Path,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        if has_owners() {
            self.0
                .redirect_application_legal_information_path(path, id, owner_id)
        } else {
            self.0
                .redirect_application_legal_information_path_deprecated(path, id)
        }
    }

    /// Removes all redirections and opens the storage again.
    pub fn refresh(&self) -> Result {
        self.0.refresh()
    }

    pub fn redirect_application_program_path(
        &self,
        path: &Path,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        if has_owners() {
            self.0.redirect_application_program_path(path, id, owner_id)
        } else {
            self.0
                .redirect_application_program_path_deprecated(path, id)
        }
    }

    /// Removes the redirections of applications, but keeps those that belong to one of the
    /// programs. Before 9.0.0 the service removes all of them.
    pub fn clear_application_redirection(&self, excluding_ids: &[ProgramId]) -> Result {
        if has_owners() {
            self.0.clear_application_redirection(excluding_ids)
        } else {
            self.0.clear_application_redirection_deprecated()
        }
    }

    pub fn erase_program_redirection(&self, id: ProgramId) -> Result {
        self.0.erase_program_redirection(id)
    }

    pub fn erase_application_control_redirection(&self, id: ProgramId) -> Result {
        self.0.erase_application_control_redirection(id)
    }

    pub fn erase_application_html_document_redirection(&self, id: ProgramId) -> Result {
        self.0.erase_application_html_document_redirection(id)
    }

    pub fn erase_application_legal_information_redirection(&self, id: ProgramId) -> Result {
        self.0.erase_application_legal_information_redirection(id)
    }

    pub fn resolve_program_path_for_debug(&self, id: ProgramId) -> Result<Path> {
        let mut path = Path::EMPTY;
        self.0.resolve_program_path_for_debug(&mut path, id)?;
        Ok(path)
    }

    pub fn redirect_program_path_for_debug(&self, path: &Path, id: ProgramId) -> Result {
        self.0.redirect_program_path_for_debug(path, id)
    }

    pub fn redirect_application_program_path_for_debug(
        &self,
        path: &Path,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        if has_owners() {
            self.0
                .redirect_application_program_path_for_debug(path, id, owner_id)
        } else {
            self.0
                .redirect_application_program_path_for_debug_deprecated(path, id)
        }
    }

    pub fn erase_program_redirection_for_debug(&self, id: ProgramId) -> Result {
        self.0.erase_program_redirection_for_debug(id)
    }

    /// Only finds redirections from now on.
    pub fn disable(&self) -> Result {
        self.0.disable()
    }
}

/// Finds programs that other programs registered.
///
/// Paths have an owner since 9.0.0. Older services ignore it.
#[doc(alias = "RemoteRegisteredLocationResolverImpl")]
#[derive(Debug)]
pub struct RegisteredLocationResolver(RegisteredLocationResolverClient<Session>);

impl From<Session> for RegisteredLocationResolver {
    fn from(session: Session) -> Self {
        Self(session.into())
    }
}

impl RegisteredLocationResolver {
    pub fn resolve_program_path(&self, id: ProgramId) -> Result<Path> {
        let mut path = Path::EMPTY;
        self.0.resolve_program_path(&mut path, id)?;
        Ok(path)
    }

    pub fn register_program_path(&self, path: &Path, id: ProgramId, owner_id: ProgramId) -> Result {
        if has_owners() {
            self.0.register_program_path(path, id, owner_id)
        } else {
            self.0.register_program_path_deprecated(path, id)
        }
    }

    pub fn unregister_program_path(&self, id: ProgramId) -> Result {
        self.0.unregister_program_path(id)
    }

    pub fn redirect_program_path(&self, path: &Path, id: ProgramId, owner_id: ProgramId) -> Result {
        if has_owners() {
            self.0.redirect_program_path(path, id, owner_id)
        } else {
            self.0.redirect_program_path_deprecated(path, id)
        }
    }

    pub fn resolve_html_document_path(&self, id: ProgramId) -> Result<Path> {
        let mut path = Path::EMPTY;
        self.0.resolve_html_document_path(&mut path, id)?;
        Ok(path)
    }

    pub fn register_html_document_path(
        &self,
        path: &Path,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        if has_owners() {
            self.0.register_html_document_path(path, id, owner_id)
        } else {
            self.0.register_html_document_path_deprecated(path, id)
        }
    }

    pub fn unregister_html_document_path(&self, id: ProgramId) -> Result {
        self.0.unregister_html_document_path(id)
    }

    pub fn redirect_html_document_path(
        &self,
        path: &Path,
        id: ProgramId,
        owner_id: ProgramId,
    ) -> Result {
        if has_owners() {
            self.0.redirect_html_document_path(path, id, owner_id)
        } else {
            self.0.redirect_html_document_path_deprecated(path, id)
        }
    }

    /// Removes all paths.
    pub fn refresh(&self) -> Result {
        self.0.refresh()
    }

    /// Removes all paths that do not belong to one of the programs.
    pub fn refresh_excluding(&self, ids: &[ProgramId]) -> Result {
        self.0.refresh_excluding(ids)
    }
}

/// Finds add-on contents that other programs registered.
#[derive(Debug)]
pub struct AddOnContentLocationResolver(AddOnContentLocationResolverClient<Session>);

impl From<Session> for AddOnContentLocationResolver {
    fn from(session: Session) -> Self {
        Self(session.into())
    }
}

impl AddOnContentLocationResolver {
    pub fn resolve_add_on_content_path(&self, id: DataId) -> Result<Path> {
        let mut path = Path::EMPTY;
        self.0.resolve_add_on_content_path(&mut path, id)?;
        Ok(path)
    }

    /// Tells the resolver which storage has a content. Before 9.0.0 the service ignores the
    /// application.
    pub fn register_add_on_content_storage(
        &self,
        id: DataId,
        application_id: ApplicationId,
        storage_id: StorageId,
    ) -> Result {
        if has_owners() {
            self.0
                .register_add_on_content_storage(id, application_id, storage_id)
        } else {
            self.0
                .register_add_on_content_storage_deprecated(id, storage_id)
        }
    }

    pub fn unregister_all_add_on_content_path(&self) -> Result {
        self.0.unregister_all_add_on_content_path()
    }

    /// Removes all contents that do not belong to one of the applications.
    pub fn refresh_application_add_on_content(&self, ids: &[ApplicationId]) -> Result {
        self.0.refresh_application_add_on_content(ids)
    }

    pub fn unregister_application_add_on_content(&self, id: ApplicationId) -> Result {
        self.0.unregister_application_add_on_content(id)
    }

    /// Returns both paths of a content. The second one is empty if there is only one.
    pub fn registered_add_on_content_paths(&self, id: DataId) -> Result<[Path; 2]> {
        let mut paths = [Path::EMPTY; 2];
        let [path, path2] = &mut paths;
        self.0.registered_add_on_content_paths(path, path2, id)?;
        Ok(paths)
    }

    pub fn register_add_on_content_path(
        &self,
        id: DataId,
        application_id: ApplicationId,
        path: &Path,
    ) -> Result {
        self.0
            .register_add_on_content_path(id, application_id, path)
    }

    pub fn register_add_on_content_paths(
        &self,
        id: DataId,
        application_id: ApplicationId,
        path: &Path,
        path2: &Path,
    ) -> Result {
        self.0
            .register_add_on_content_paths(id, application_id, path, path2)
    }
}
