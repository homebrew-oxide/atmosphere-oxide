// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_err::ErrorContext;
use ams_ncm::Path;
use ams_ncm_types::{ContentId, ContentMetaKey};
use ams_results::Result;
use ams_sf::{CopyHandle, InStruct, MapAlias, Object, OutCopyHandle, OutStruct, interface, values};
use bytemuck::{Pod, Zeroable};

#[doc(alias = "FirmwareVariationCountMax")]
pub const FIRMWARE_VARIATION_COUNT_MAX: usize = 16;

/// What a directory with a system update has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct UpdateInformation {
    pub version: u32,
    /// One if the update can install the driver for exFAT.
    pub exfat_supported: u8,
    pub reserved: [u8; 3],
    pub firmware_variation_count: u32,
    /// The kinds of consoles that the update knows.
    pub firmware_variation_ids: [u32; FIRMWARE_VARIATION_COUNT_MAX],
}

/// The content that is missing or damaged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct UpdateValidationInfo {
    pub invalid_key: ContentMetaKey,
    pub invalid_content_id: ContentId,
}

/// How far the preparation is, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct SystemUpdateProgress {
    pub current_size: i64,
    pub total_size: i64,
}

const _: () = {
    assert!(size_of::<UpdateInformation>() == 0x4C);
    assert!(size_of::<UpdateValidationInfo>() == 0x20);
    assert!(size_of::<SystemUpdateProgress>() == 0x10);
};

values!(
    UpdateInformation,
    UpdateValidationInfo,
    SystemUpdateProgress
);

interface! {
    /// Something that takes a while. The event that comes with it tells when it is done.
    pub trait IAsyncResult(0x66E1_ADBD) => AsyncResultClient {
        /// Returns how it ended, and a success before that.
        [0] fn get(&self) -> Result;
        [1] fn cancel(&self) -> Result;
        [2] fn get_error_context(&self, context: OutStruct<'_, ErrorContext, MapAlias>) -> Result;
    }
}

interface! {
    /// The service `ams:su`. Paths are absolute on the SD card.
    pub trait ISystemUpdateInterface(0) => SystemUpdateClient {
        [0] fn get_update_information(&self, path: InStruct<'_, Path>) -> Result<UpdateInformation>;
        /// Checks all contents. Returns the result of those that every console needs, the result of
        /// those with the driver for exFAT, and the content that they are about.
        [1] fn validate_update(&self, path: InStruct<'_, Path>)
            -> Result<(u32, u32, UpdateValidationInfo)>;
        /// Chooses the update. This only works once until the console starts again. The client may
        /// not access the memory that it lends.
        [2] fn setup_update(
            &self,
            transfer_memory: CopyHandle,
            transfer_memory_size: u64,
            path: InStruct<'_, Path>,
            exfat: bool,
        ) -> Result;
        [3] fn setup_update_with_variation(
            &self,
            transfer_memory: CopyHandle,
            transfer_memory_size: u64,
            path: InStruct<'_, Path>,
            exfat: bool,
            firmware_variation_id: u32,
        ) -> Result;
        /// Starts to copy the contents. The event is signaled at the end.
        [4] fn request_prepare_update(&self) -> Result<(OutCopyHandle, Object<dyn IAsyncResult>)>;
        [5] fn get_prepare_update_progress(&self) -> Result<SystemUpdateProgress>;
        [6] fn has_prepared_update(&self) -> Result<bool>;
        /// Installs the contents and the boot images.
        [7] fn apply_prepared_update(&self) -> Result;
    }
}
