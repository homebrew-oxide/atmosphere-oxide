// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fs::{CodeVerificationData, ContentAttributes};
use ams_ncm_types::{ProgramId, StorageId};
use ams_sf::{
    ClientProcessId, InBuffer, InStruct, Object, OutBuffer, OutStruct, Result, interface,
};

use crate::{IFileSystem, Path};

interface! {
    /// The service `fsp-ldr`, which opens the code of programs for the loader.
    pub trait IFileSystemProxyForLoader(0xDC92_EE15) => FileSystemProxyForLoaderClient {
        [0, ..=V9_2_0] fn open_code_file_system_deprecated(
            &self,
            path: InStruct<'_, Path>,
            program_id: ProgramId,
        ) -> Result<Object<dyn IFileSystem>>;
        [0, V10_0_0..=V15_0_1] fn open_code_file_system_deprecated2(
            &self,
            verification_data: OutStruct<'_, CodeVerificationData>,
            path: InStruct<'_, Path>,
            program_id: ProgramId,
        ) -> Result<Object<dyn IFileSystem>>;
        [0, V16_0_0..=V16_1_0] fn open_code_file_system_deprecated3(
            &self,
            verification_data: OutStruct<'_, CodeVerificationData>,
            path: InStruct<'_, Path>,
            attributes: ContentAttributes,
            program_id: ProgramId,
        ) -> Result<Object<dyn IFileSystem>>;
        /// `verification_data` has room for a [`CodeVerificationData`].
        [0, V17_0_0..=V19_0_1] fn open_code_file_system_deprecated4(
            &self,
            verification_data: OutBuffer<'_>,
            path: InStruct<'_, Path>,
            attributes: ContentAttributes,
            program_id: ProgramId,
        ) -> Result<Object<dyn IFileSystem>>;
        /// `verification_data` has room for a [`CodeVerificationData`].
        [0, V20_0_0..] fn open_code_file_system(
            &self,
            verification_data: OutBuffer<'_>,
            attributes: ContentAttributes,
            program_id: ProgramId,
            storage_id: StorageId,
        ) -> Result<Object<dyn IFileSystem>>;
        [1] fn is_archived_program(&self, process_id: u64) -> Result<bool>;
        /// Must be the first request.
        [2, V4_0_0..] fn set_current_process(&self, client: ClientProcessId) -> Result;
    }
}

interface! {
    /// The service `fsp-pr`, which learns from the process manager what programs may do.
    pub trait IProgramRegistry(0xDA73_738C) => ProgramRegistryClient {
        /// The buffers have what the program asks for and what its owner allows.
        [0] fn register_program(
            &self,
            process_id: u64,
            program_id: ProgramId,
            storage_id: StorageId,
            data: InBuffer<'_>,
            data_size: i64,
            descriptor: InBuffer<'_>,
            descriptor_size: i64,
        ) -> Result;
        [1] fn unregister_program(&self, process_id: u64) -> Result;
        /// Must be the first request.
        [2] fn set_current_process(&self, client: ClientProcessId) -> Result;
        [256] fn set_enabled_program_verification(&self, is_enabled: bool) -> Result;
    }
}
