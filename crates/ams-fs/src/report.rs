// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the file system server reports about itself.

use ams_sf::values;
use bytemuck::{Pod, Zeroable};

/// How often the driver of a storage failed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct StorageErrorInfo {
    pub num_activation_failures: u32,
    pub num_activation_error_corrections: u32,
    pub num_read_write_failures: u32,
    pub num_read_write_error_corrections: u32,
}

/// The last error of the FAT driver.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FatError {
    pub error: i32,
    pub extra_error: i32,
    pub drive_id: i32,
    pub name: [u8; FatError::NAME_MAX_LENGTH],
    reserved: [u8; 4],
}

impl FatError {
    #[doc(alias = "FatErrorNameMaxLength")]
    pub const NAME_MAX_LENGTH: usize = 0x10;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FatReportInfo1 {
    pub open_file_peak_count: u16,
    pub open_directory_peak_count: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FatReportInfo2 {
    pub open_unique_file_entry_peak_count: u16,
    pub open_unique_directory_entry_peak_count: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FatSafeInfo {
    pub result: u32,
    pub error_number: u32,
    pub safe_error_number: u32,
}

/// Problems that the file system server found since the last report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FileSystemProxyErrorInfo {
    pub rom_fs_remount_for_data_corruption_count: u32,
    pub rom_fs_unrecoverable_data_corruption_by_remount_count: u32,
    pub fat_fs_error: FatError,
    pub rom_fs_recovered_by_invalidate_cache_count: u32,
    pub save_data_index_count: u32,
    pub bis_system_fat_report_info_1: FatReportInfo1,
    pub bis_user_fat_report_info_1: FatReportInfo1,
    pub sd_card_fat_report_info_1: FatReportInfo1,
    pub bis_system_fat_report_info_2: FatReportInfo2,
    pub bis_user_fat_report_info_2: FatReportInfo2,
    pub sd_card_fat_report_info_2: FatReportInfo2,
    pub rom_fs_deep_retry_start_count: u32,
    pub rom_fs_unrecoverable_by_game_card_access_failed_count: u32,
    pub bis_system_fat_safe_info: FatSafeInfo,
    pub bis_user_fat_safe_info: FatSafeInfo,
    reserved: [u8; 0x18],
}

/// How much memory the file system server used since the last report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct MemoryReportInfo {
    pub pooled_buffer_peak_free_size: u64,
    pub pooled_buffer_retried_count: u64,
    pub pooled_buffer_reduce_allocation_count: u64,
    pub buffer_manager_peak_free_size: u64,
    pub buffer_manager_retried_count: u64,
    pub exp_heap_peak_free_size: u64,
    pub buffer_pool_peak_free_size: u64,
    pub patrol_read_allocate_buffer_success_count: u64,
    pub patrol_read_allocate_buffer_failure_count: u64,
    pub buffer_manager_peak_total_allocatable_size: u64,
    pub buffer_pool_max_allocate_size: u64,
    pub pooled_buffer_failed_ideal_allocation_count_on_async_access: u64,
    reserved: [u8; 0x20],
}

const _: () = {
    assert!(size_of::<StorageErrorInfo>() == 0x10);
    assert!(size_of::<FatError>() == 0x20);
    assert!(size_of::<FatReportInfo1>() == 4);
    assert!(size_of::<FatReportInfo2>() == 4);
    assert!(size_of::<FatSafeInfo>() == 12);
    assert!(size_of::<FileSystemProxyErrorInfo>() == 0x80);
    assert!(size_of::<MemoryReportInfo>() == 0x80);
};

values!(StorageErrorInfo, FileSystemProxyErrorInfo, MemoryReportInfo);
