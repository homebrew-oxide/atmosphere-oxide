// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The interfaces of the service `lr`.
//!
//! Commands with the suffix `_deprecated` do not say to which program a path belongs.

use ams_ncm_types::{ApplicationId, DataId, ProgramId, StorageId};
use ams_results::Result;
use ams_sf::{InArray, InStruct, MapAlias, Object, OutStruct, interface};

use crate::Path;

interface! {
    /// The service, which hands out resolvers.
    pub trait ILocationResolverManager(0xB295_0191) => LocationResolverManagerClient {
        [0] fn open_location_resolver(
            &self,
            storage_id: StorageId,
        ) -> Result<Object<dyn ILocationResolver>>;
        [1] fn open_registered_location_resolver(
            &self,
        ) -> Result<Object<dyn IRegisteredLocationResolver>>;
        [2] fn refresh_location_resolver(&self, storage_id: StorageId) -> Result;
        [3, V2_0_0..] fn open_add_on_content_location_resolver(
            &self,
        ) -> Result<Object<dyn IAddOnContentLocationResolver>>;
        /// Disables the resolvers of all other storages.
        [4, V15_0_0..] fn set_enabled(&self, storage_ids: InArray<'_, StorageId, MapAlias>)
            -> Result;
    }
}

interface! {
    /// Finds the contents of one storage. A redirection has priority over what is installed.
    pub trait ILocationResolver(0xB36C_8B0E) => LocationResolverClient {
        [0] fn resolve_program_path(&self, path: OutStruct<'_, Path>, id: ProgramId) -> Result;
        [1] fn redirect_program_path(&self, path: InStruct<'_, Path>, id: ProgramId) -> Result;
        [2] fn resolve_application_control_path(
            &self,
            path: OutStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [3] fn resolve_application_html_document_path(
            &self,
            path: OutStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [4] fn resolve_data_path(&self, path: OutStruct<'_, Path>, id: DataId) -> Result;
        [5, ..=V8_1_1] fn redirect_application_control_path_deprecated(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [5, V9_0_0..] fn redirect_application_control_path(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
            owner_id: ProgramId,
        ) -> Result;
        [6, ..=V8_1_1] fn redirect_application_html_document_path_deprecated(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [6, V9_0_0..] fn redirect_application_html_document_path(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
            owner_id: ProgramId,
        ) -> Result;
        [7] fn resolve_application_legal_information_path(
            &self,
            path: OutStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [8, ..=V8_1_1] fn redirect_application_legal_information_path_deprecated(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [8, V9_0_0..] fn redirect_application_legal_information_path(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
            owner_id: ProgramId,
        ) -> Result;
        [9] fn refresh(&self) -> Result;
        [10, V5_0_0..=V8_1_1] fn redirect_application_program_path_deprecated(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [10, V9_0_0..] fn redirect_application_program_path(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
            owner_id: ProgramId,
        ) -> Result;
        [11, V5_0_0..=V8_1_1] fn clear_application_redirection_deprecated(&self) -> Result;
        /// Keeps the redirections that belong to one of the programs.
        [11, V9_0_0..] fn clear_application_redirection(
            &self,
            excluding_ids: InArray<'_, ProgramId>,
        ) -> Result;
        [12, V5_0_0..] fn erase_program_redirection(&self, id: ProgramId) -> Result;
        [13, V5_0_0..] fn erase_application_control_redirection(&self, id: ProgramId) -> Result;
        [14, V5_0_0..] fn erase_application_html_document_redirection(
            &self,
            id: ProgramId,
        ) -> Result;
        [15, V5_0_0..] fn erase_application_legal_information_redirection(
            &self,
            id: ProgramId,
        ) -> Result;
        [16, V7_0_0..] fn resolve_program_path_for_debug(
            &self,
            path: OutStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [17, V7_0_0..] fn redirect_program_path_for_debug(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [18, V7_0_0..=V8_1_1] fn redirect_application_program_path_for_debug_deprecated(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [18, V9_0_0..] fn redirect_application_program_path_for_debug(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
            owner_id: ProgramId,
        ) -> Result;
        [19, V7_0_0..] fn erase_program_redirection_for_debug(&self, id: ProgramId) -> Result;
        /// Only finds redirections from now on.
        [20, V15_0_0..] fn disable(&self) -> Result;
    }
}

interface! {
    /// Finds programs that other programs registered.
    pub trait IRegisteredLocationResolver(0x3534_6AC9) => RegisteredLocationResolverClient {
        [0] fn resolve_program_path(&self, path: OutStruct<'_, Path>, id: ProgramId) -> Result;
        [1, ..=V8_1_1] fn register_program_path_deprecated(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [1, V9_0_0..] fn register_program_path(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
            owner_id: ProgramId,
        ) -> Result;
        [2] fn unregister_program_path(&self, id: ProgramId) -> Result;
        [3, ..=V8_1_1] fn redirect_program_path_deprecated(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [3, V9_0_0..] fn redirect_program_path(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
            owner_id: ProgramId,
        ) -> Result;
        [4, V2_0_0..] fn resolve_html_document_path(
            &self,
            path: OutStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [5, V2_0_0..=V8_1_1] fn register_html_document_path_deprecated(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [5, V9_0_0..] fn register_html_document_path(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
            owner_id: ProgramId,
        ) -> Result;
        [6, V2_0_0..] fn unregister_html_document_path(&self, id: ProgramId) -> Result;
        [7, V2_0_0..=V8_1_1] fn redirect_html_document_path_deprecated(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
        ) -> Result;
        [7, V9_0_0..] fn redirect_html_document_path(
            &self,
            path: InStruct<'_, Path>,
            id: ProgramId,
            owner_id: ProgramId,
        ) -> Result;
        [8, V7_0_0..] fn refresh(&self) -> Result;
        /// Keeps the paths that belong to one of the programs.
        [9, V9_0_0..] fn refresh_excluding(&self, ids: InArray<'_, ProgramId>) -> Result;
    }
}

interface! {
    /// Finds add-on contents that other programs registered.
    pub trait IAddOnContentLocationResolver(0x7761_7E39) => AddOnContentLocationResolverClient {
        [0, V2_0_0..] fn resolve_add_on_content_path(
            &self,
            path: OutStruct<'_, Path>,
            id: DataId,
        ) -> Result;
        [1, V2_0_0..=V8_1_1] fn register_add_on_content_storage_deprecated(
            &self,
            id: DataId,
            storage_id: StorageId,
        ) -> Result;
        [1, V9_0_0..] fn register_add_on_content_storage(
            &self,
            id: DataId,
            application_id: ApplicationId,
            storage_id: StorageId,
        ) -> Result;
        [2, V2_0_0..] fn unregister_all_add_on_content_path(&self) -> Result;
        /// Keeps the contents that belong to one of the applications.
        [3, V9_0_0..] fn refresh_application_add_on_content(
            &self,
            ids: InArray<'_, ApplicationId>,
        ) -> Result;
        [4, V9_0_0..] fn unregister_application_add_on_content(&self, id: ApplicationId) -> Result;
        /// Returns both paths of a content. The second one is empty if there is only one.
        [5, V15_0_0..] fn registered_add_on_content_paths(
            &self,
            path: OutStruct<'_, Path, MapAlias>,
            path2: OutStruct<'_, Path, MapAlias>,
            id: DataId,
        ) -> Result;
        [6, V15_0_0..] fn register_add_on_content_path(
            &self,
            id: DataId,
            application_id: ApplicationId,
            path: InStruct<'_, Path, MapAlias>,
        ) -> Result;
        [7, V15_0_0..] fn register_add_on_content_paths(
            &self,
            id: DataId,
            application_id: ApplicationId,
            path: InStruct<'_, Path, MapAlias>,
            path2: InStruct<'_, Path, MapAlias>,
        ) -> Result;
    }
}
