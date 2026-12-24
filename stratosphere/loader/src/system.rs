// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::borrow::Cow;
use alloc::boxed::Box;
use core::ops::DerefMut;

use ams_fs::{CodeVerificationData, FileSystem};
use ams_fs_atmosphere::ProgramCode;
use ams_ncm::Path;
use ams_ncm_types::{ProgramId, StorageId};
use ams_results::Result;
use ams_ro::ModuleId;
use ams_sm::OverrideStatus;
use ams_svc::{CreateProcessParameter, MemoryPermission};
use ams_svc_user::{Handle, OwnedHandle};

/// What the loader needs from the rest of the system.
pub trait System: Send + Sync + 'static {
    /// Memory of another process, until it is dropped.
    type Memory: DerefMut<Target = [u8]>;

    /// See `ams_svc_user::create_process`.
    fn create_process(
        &self,
        parameter: &CreateProcessParameter,
        capabilities: &[u32],
    ) -> Result<OwnedHandle>;

    /// See `ams_os::memory::ProcessMemory::map`.
    ///
    /// # Safety
    ///
    /// Nothing else may access the memory until the value is dropped.
    unsafe fn map(&self, process: Handle, address: u64, size: usize) -> Result<Self::Memory>;

    /// See `ams_os::memory::set_process_memory_permission`.
    fn set_permission(
        &self,
        process: Handle,
        address: u64,
        size: u64,
        permission: MemoryPermission,
    ) -> Result;

    /// Returns a number from zero to `max` that nobody can guess.
    #[doc(alias = "GenerateSecureRandom")]
    fn random(&self, max: u64) -> u64;

    /// Returns whether the console is one for developers.
    #[doc(alias = "IsDevelopment")]
    fn is_development(&self) -> bool;

    /// Returns whether the user wants USB 3.0 in all programs.
    #[doc(alias = "IsUsb30ForceEnabled")]
    fn is_usb_30_force_enabled(&self) -> bool;

    /// Applies the patches of the user.
    #[doc(alias = "LocateAndApplyIpsPatchesToModule")]
    fn apply_patches(&self, module_id: ModuleId, module: &mut [u8]);

    /// Decides what to replace in a program that starts now.
    #[doc(alias = "CaptureOverrideStatus")]
    fn capture_override_status(&self, program_id: ProgramId) -> OverrideStatus;

    /// Returns the path of the homebrew loader on the SD card, which starts with a slash.
    #[doc(alias = "GetHblPath")]
    fn hbl_path(&self) -> Cow<'static, [u8]>;

    /// Returns whether programs can use the SD card already.
    #[doc(alias = "IsSdCardInitialized")]
    fn is_sd_card_initialized(&self) -> bool;

    /// See `ams_fs_atmosphere::open_code_for_atmosphere_with_redirection`.
    #[doc(alias = "MountCodeForAtmosphereWithRedirection")]
    fn open_redirected_code(
        &self,
        program: &ProgramCode<'_>,
        hbl_path: Option<&[u8]>,
        is_specific: bool,
    ) -> Result<Box<dyn FileSystem>>;

    /// See `ams_fs_atmosphere::open_code_for_atmosphere`.
    #[doc(alias = "MountCodeForAtmosphere")]
    fn open_code(&self, program: &ProgramCode<'_>) -> Result<Box<dyn FileSystem>>;

    /// See `ams_fs_client::open_code_file_system`.
    #[doc(alias = "MountCode")]
    fn open_installed_code(
        &self,
        program: &ProgramCode<'_>,
    ) -> Result<(Box<dyn FileSystem>, CodeVerificationData)>;

    /// Returns the path of a program for which another one registered it.
    #[doc(alias = "RegisteredLocationResolver")]
    fn registered_program_path(&self, program_id: ProgramId) -> Result<Path>;

    fn program_path(&self, storage_id: StorageId, program_id: ProgramId) -> Result<Path>;

    fn redirect_program_path(
        &self,
        storage_id: StorageId,
        program_id: ProgramId,
        path: &Path,
    ) -> Result;

    fn html_document_path(&self, storage_id: StorageId, program_id: ProgramId) -> Result<Path>;

    fn redirect_html_document_path(
        &self,
        storage_id: StorageId,
        program_id: ProgramId,
        path: &Path,
    ) -> Result;
}
